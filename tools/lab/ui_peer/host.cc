// SPDX-License-Identifier: GPL-3.0-or-later
// Offline LV2 host. IPC and tests run on the control thread, never a DAW audio thread.
#include "protocol.h"
#include <lilv/lilv.h>
#include <sys/wait.h>
#include <spawn.h>
#include <signal.h>
#include <cstdio>
#include <memory>
#include <vector>

using namespace eq;

struct Engine {
	IDs ids;
	std::unique_ptr<LilvWorld, decltype (&lilv_world_free)> world {lilv_world_new (), lilv_world_free};
	std::unique_ptr<LilvInstance, decltype (&lilv_instance_free)> instance {nullptr, lilv_instance_free};
	std::vector<Message> inputs;
	float values[64] {};
	float audio[4][256] {};
	alignas(8) unsigned char in[512] {}, out[131072] {};

	Engine () {
		auto* w = world.get ();
		lilv_world_load_all (w);
		auto* uri = lilv_new_uri (w, dsp_uri);
		auto* plugin = lilv_plugins_get_by_uri (lilv_world_get_all_plugins (w), uri);
		lilv_node_free (uri);
		check (plugin && lilv_plugin_get_num_ports (plugin) == 64, "expected EQ10Q Stereo");
		instance.reset (lilv_plugin_instantiate (plugin, 48000, ids.features));
		check (instance && mapped ("/bank/sapistaEQv2.lv2/eq10qs.so"), "wrong DSP");
		float low[64], high[64];
		lilv_plugin_get_port_ranges_float (plugin, low, high, values);
		auto* input = lilv_new_uri (w, LV2_CORE__InputPort);
		auto* ctl = lilv_new_uri (w, LV2_CORE__ControlPort);
		auto* integer = lilv_new_uri (w, LV2_CORE__integer);
		auto* toggle = lilv_new_uri (w, LV2_CORE__toggled);
		for (uint32_t i = 0; i < 64; ++i) {
			auto* port = lilv_plugin_get_port_by_index (plugin, i);
			check (port, "missing port");
			void* data = &values[i];
			if (i >= 3 && i <= 6) data = audio[i - 3];
			else if (i == control) data = in;
			else if (i == notify) data = out;
			else {
				check (lilv_port_is_a (plugin, port, ctl), "unexpected port layout");
				if (!std::isfinite (values[i])) values[i] = 0;
				if (lilv_port_is_a (plugin, port, input)) {
					Message m {Op::init, i, values[i], low[i], high[i]};
					m.discrete = lilv_port_has_property (plugin, port, integer) || lilv_port_has_property (plugin, port, toggle);
					std::snprintf (m.name, sizeof m.name, "%s", lilv_node_as_string (lilv_port_get_symbol (plugin, port)));
					if (i == gain) check (!strcmp (m.name, "output_gain") && low[i] == -20 && high[i] == 20,
					                      "wrong Out Gain");
					inputs.push_back (m);
				}
			}
			lilv_instance_connect_port (instance.get (), i, data);
		}
		lilv_node_free (integer);
		lilv_node_free (toggle);
		lilv_node_free (input);
		lilv_node_free (ctl);
		check (inputs.size () == 54, "unexpected input count");
		for (int i = 0; i < 256; ++i)
			audio[0][i] = audio[1][i] = 0.0625 * std::sin (i * std::acos (-1.) / 32);
		lilv_instance_activate (instance.get ());
	}

	~Engine () { lilv_instance_deactivate (instance.get ()); }

	void render (const Message* request = nullptr, LV2_URID type = 0) {
		auto* seq = reinterpret_cast<LV2_Atom_Sequence*> (in);
		*seq = {{sizeof seq->body, ids.sequence}, {0, 0}};
		if (request) {
			check (request->port == control && request->size == sizeof (LV2_Atom_Object), "unexpected atom request");
			auto* object = request->as_object (ids, type);
			struct { LV2_Atom_Event event; LV2_Atom_Object_Body body; } payload {};
			payload.event.body = object->atom;
			payload.body = object->body;
			check (lv2_atom_sequence_append_event (seq, sizeof in - sizeof (LV2_Atom), &payload.event), "atom append");
		}
		auto* result = reinterpret_cast<LV2_Atom*> (out);
		*result = {sizeof out - sizeof (LV2_Atom), IDs::map (&ids, LV2_ATOM__Chunk)};
		lilv_instance_run (instance.get (), 256);
	}

	Message notification (Op op) {
		auto* seq = reinterpret_cast<const LV2_Atom_Sequence*> (out);
		check (seq->atom.type == ids.sequence && seq->atom.size >= sizeof seq->body + sizeof (LV2_Atom_Event) &&
		       seq->atom.size <= sizeof out - sizeof (LV2_Atom), "missing DSP reply");
		auto* event = lv2_atom_sequence_begin (&seq->body);
		Message reply {op, notify};
		check (event->body.size <= sizeof reply.data - sizeof (LV2_Atom) &&
		       sizeof seq->body + sizeof *event + event->body.size <= seq->atom.size, "invalid response length");
		reply.size = lv2_atom_total_size (&event->body);
		memcpy (reply.data, &event->body, reply.size);
		return reply;
	}

	Message sample_rate (const Message& request) {
		render (&request, ids.request);
		auto reply = notification (Op::atom);
		auto* obj = reply.as_object (ids, ids.response);
		const LV2_Atom* rate = nullptr;
		check (lv2_atom_object_get (obj, ids.key, &rate, 0) == 1 && rate && rate->type == ids.number &&
		       rate->size == sizeof (double) && reinterpret_cast<const LV2_Atom_Double*> (rate)->body == 48000.,
		       "expected 48 kHz from EQ10Q");
		return reply;
	}

	Message analyze (const Message& request) {
		render (&request, ids.on);
		for (int block = 1; block < 16; ++block) render ();
		auto reply = notification (Op::spectrum);
		auto* obj = reply.as_object (ids, ids.spectrum);
		const LV2_Atom* bins = nullptr;
		check (lv2_atom_object_get (obj, ids.bins, &bins, 0) == 1 && bins && bins->type == ids.vector &&
		       bins->size == sizeof (LV2_Atom_Vector_Body) + 2049 * sizeof (double), "unexpected spectrum");
		const auto* vec = reinterpret_cast<const LV2_Atom_Vector*> (bins);
		check (vec->body.child_type == ids.number && vec->body.child_size == sizeof (double), "FFT bin type");
		const auto* data = reinterpret_cast<const double*> (&vec->body + 1);
		check (reinterpret_cast<const unsigned char*> (data + 2049) <= reply.data + reply.size, "short spectrum");
		unsigned peak = 0;
		for (unsigned i = 0; i < 2049; ++i) {
			check (std::isfinite (data[i]), "nonfinite FFT");
			if (data[i] > data[peak]) peak = i;
		}
		check (peak == 64, "expected 750 Hz FFT peak");
		return reply;
	}

	double measure () {
		for (int block = 0; block < 16; ++block) render ();
		double db = 0;
		for (int c = 0; c < 2; ++c) {
			double x = 0, y = 0;
			for (int i = 0; i < 256; ++i) {
				x += audio[c][i] * audio[c][i];
				y += audio[2 + c][i] * audio[2 + c][i];
			}
			db = 10 * std::log10 (y / x);
			check (std::abs (db - values[gain]) < 0.06, "unexpected DSP gain");
		}
		return db;
	}
};

struct Peer {
	int fd;
	pid_t child = -1;

	explicit Peer (bool generic) {
		int pair[2];
		check (!socketpair (AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, pair), "socketpair");
		fd = pair[0];
		posix_spawn_file_actions_t actions;
		if (posix_spawn_file_actions_init (&actions)) {
			close (pair[0]);
			close (pair[1]);
			throw std::runtime_error ("spawn actions");
		}
		int status = posix_spawn_file_actions_adddup2 (&actions, pair[1], 3);
		char program[] = "/peer", mode[16];
		std::strcpy (mode, generic ? "generic" : "native");
		char* args[] = {program, mode, nullptr};
		if (!status) status = posix_spawn (&child, program, &actions, nullptr, args, environ);
		posix_spawn_file_actions_destroy (&actions);
		close (pair[1]);
		if (status) close (fd);
		check (!status, "spawn peer");
	}

	void send (const Message& msg) { check (msg.send_to (fd), "send failed"); }

	void finish (int expected) {
		int status = 0;
		for (int i = 0; i < 200; ++i) {
			if (waitpid (child, &status, WNOHANG) == child) {
				child = -1;
				check (WIFEXITED (status) && WEXITSTATUS (status) == expected, "peer exit status");
				return;
			}
			usleep (10000);
		}
		throw std::runtime_error ("peer failed to exit");
	}

	~Peer () {
		close (fd);
		if (child > 0) {
			kill (child, SIGKILL);
			while (waitpid (child, nullptr, 0) < 0 && errno == EINTR) {}
		}
	}

	bool show (Engine& dsp, bool generic) {
		if (!generic) {
			auto first = Message::receive (fd, 5000);
			if (first.op == Op::failed) return false;
			send (dsp.sample_rate (first));
		}
		for (auto init : dsp.inputs) {
			init.value = dsp.values[init.port];
			send (init);
		}
		send ({Op::show});
		auto ready = Message::receive (fd, 5000);
		// EQ10Q echoes its initial LR/MS selection. Accept only the unchanged value once.
		if (!generic && ready.op == Op::value && ready.port == 63 && ready.value == dsp.values[63])
			ready = Message::receive (fd, 5000);
		check (ready.op == Op::ready && ready.value == child && child != getpid () &&
		       ready.port == (generic ? 54u : 0u), "peer startup failed");
		check (!mapped ("libgtk") && !mapped ("libytk") && !mapped ("eq10q_gui.so"), "toolkit in DSP process");
		return true;
	}

	void analyze (Engine& dsp) {
		send ({Op::toggle});
		send (dsp.analyze (Message::receive (fd, 3000)));
		send ({Op::toggle});
		auto off = Message::receive (fd, 3000);
		dsp.render (&off, dsp.ids.off);
	}

	double step (Engine& dsp, Op direction) {
		const float start = dsp.values[gain];
		send ({direction});
		const auto msg = Message::receive (fd, 3000);
		float expected = start + (direction == Op::up ? .2f : -.2f);
		check (msg.op == Op::value && msg.port == gain && std::abs (msg.value - expected) < .001f &&
		       std::abs (msg.value) <= 20, "unexpected UI write");
		dsp.values[gain] = msg.value;
		send (msg);
		return dsp.measure ();
	}

	double adjust (Engine& dsp, float start, Op direction) {
		dsp.values[gain] = start;
		send ({Op::value, gain, start});
		return step (dsp, direction);
	}
};

int main (int argc, char** argv) try {
	guard ();
	check (argc == 2, "expected test case");
	Engine dsp;
	std::string mode (argv[1]);
	std::string reason = "none";
	double down_db = 0, up_db = 0;
	auto exercise = [&] (Peer& peer) {
		down_db = peer.adjust (dsp, -6.2f, Op::up);
		up_db = peer.adjust (dsp, 3.2f, Op::down);
		peer.send ({Op::quit});
		peer.finish (0);
	};
	bool shown = false;
	try {
		Peer peer (false);
		if (!peer.show (dsp, false)) {
			peer.finish (2);
			reason = "load";
		} else {
			shown = true;
			peer.analyze (dsp);
			if (mode == "drop") {
				peer.adjust (dsp, -6.2f, Op::up);
				peer.send ({Op::drop});
				try {
					Message::receive (peer.fd, 3000);
					throw std::runtime_error ("expected peer loss");
				} catch (const Disconnected&) {
					peer.finish (37);
					throw;
				}
			}
			exercise (peer);
		}
	} catch (const Disconnected&) {
		reason = shown ? "exit" : "startup";
	} catch (const std::exception& e) {
		std::cerr << "UI: " << e.what () << std::endl;
		reason = shown ? "protocol" : "startup";
	}
	bool fallback = reason != "none";
	if (fallback) {
		Peer generic (true);
		check (generic.show (dsp, true), "generic unavailable");
		// No host update here. Resume from the last successful vendor write.
		if (mode == "drop" && reason == "exit")
			check (std::abs (generic.step (dsp, Op::up) + 5.8) < .06, "fallback lost the last value");
		exercise (generic);
	}
	std::cout << "RESULT " << mode << ' ' << (fallback ? "generic" : "native")
	          << ' ' << reason << ' ' << down_db << ' ' << up_db << std::endl;
	return 0;
} catch (const std::exception& e) {
	std::cerr << "Host: " << e.what () << std::endl;
	return 1;
}
