// SPDX-License-Identifier: GPL-3.0-or-later
// Small ExternalUI host to cover calls Studio normally pairs with cleanup.
#include "live.h"
#include "lv2_external_ui.h"
#include <dlfcn.h>
#include <sys/wait.h>
#include <cassert>

using namespace eq_live;

struct Host {
	Setup setup;
	int requests = 0, closed = 0;
	static void write (void* ctx, uint32_t port, uint32_t size, uint32_t format, const void* data) {
		auto& self = *static_cast<Host*> (ctx);
		assert (port == 62 && format == self.setup.ids[Transfer] && self.setup.command (data, size));
		LV2_Atom_Object obj;
		memcpy (&obj, data, sizeof obj);
		if (obj.body.otype == self.setup.ids[Request]) self.requests++;
	}
};

static void check_frames (const Setup& s) {
	assert (!writable (3, 0) && !writable (0, .5) && !writable (2, NAN) && !writable (2, 20.1));
	assert (writable (2, -.2) && writable (63, 1));
	struct RateMsg {
		LV2_Atom_Object obj;
		LV2_Atom_Property_Body key;
		double hz;
	} rate {{{32, s.ids[Object]}, {0, s.ids[Rate]}}, {s.ids[RateKey], 0, {8, s.ids[Double]}}, 48000};
	assert (s.reply (&rate, sizeof rate));
	assert (!s.reply (&rate, sizeof rate - 1));
	rate.hz = NAN;
	assert (!s.reply (&rate, sizeof rate));
	rate.hz = 48000;
	rate.key.key++;
	assert (!s.reply (&rate, sizeof rate));
	int fd[2];
	assert (!socketpair (AF_UNIX, SOCK_SEQPACKET, 0, fd));
	Packet pkt;
	Header bad {Op::port, 1, 4, 0};
	assert (send (fd[0], &bad, sizeof bad, 0) == sizeof bad && pkt.receive (fd[1]) < 0);
	assert (!post (fd[0], Op::port, 61, max_frame + 1, s.ids[Transfer], &rate));
	assert (post (fd[0], Op::show, 4) && pkt.receive (fd[1]) < 0);
	assert (post (fd[0], Op::show) && pkt.receive (fd[1]) == 1);
	close (fd[0]);
	assert (pkt.receive (fd[1]) < 0);
	close (fd[1]);
}

static void no_child () {
	assert (waitpid (-1, nullptr, WNOHANG) == -1 && errno == ECHILD);
}

int main () {
	if (!getenv ("DAWLAB_LV2_SANDBOX") || access ("/work/Test/Test.ardour", F_OK) ||
	    !getenv ("DISPLAY") || strcmp (getenv ("DISPLAY"), ":235")) return 2;
	Host host;
	for (unsigned i = 0; i < sizeof uris / sizeof *uris; ++i) host.setup.ids[i] = 1709 + i * 19;
	check_frames (host.setup);
	LV2_URID_Map mapper {&host.setup, Setup::map};
	lv2_external_ui_host handler {[] (void* ctx) { static_cast<Host*> (ctx)->closed++; }, "lifecycle"};
	LV2_Feature map {LV2_URID__map, &mapper}, ext {LV2_EXTERNAL_UI_KX__Host, &handler};
	const LV2_Feature* features[] = {&map, &ext, nullptr};
	const char* dir = "/optional/dawlab-eq10q-ui.lv2/";
	auto lib = dlopen ("/optional/dawlab-eq10q-ui.lv2/eq10q-external.so", RTLD_NOW | RTLD_LOCAL);
	assert (lib);
	auto get = reinterpret_cast<LV2UI_DescriptorFunction> (dlsym (lib, "lv2ui_descriptor"));
	assert (get && get (0) && !get (1));
	auto d = get (0);
	assert (!strcmp (d->URI, external_ui));
	LV2UI_Widget widget = nullptr;
	assert (!d->instantiate (d, "urn:other", dir, Host::write, &host, &widget, features));
	assert (!d->instantiate (d, plugin, dir, Host::write, &host, &widget, features + 1));
	assert (!d->instantiate (d, plugin, "/work", Host::write, &host, &widget, features));
	auto handle = d->instantiate (d, plugin, dir, Host::write, &host, &widget, features);
	auto* ui = static_cast<lv2_external_ui*> (widget);
	auto idle = static_cast<const LV2UI_Idle_Interface*> (d->extension_data (LV2_UI__idleInterface));
	assert (handle && ui && idle && !idle->idle (handle));
	no_child ();
	float gain = -4.25;
	d->port_event (handle, 2, 4, 0, &gain);
	for (int round = 1; round <= 2; ++round) {
		ui->show (ui);
		ui->show (ui);
		for (int n = 0; n < 800 && host.requests < round; ++n) {
			if (round == 1) ui->run (ui);
			else assert (!idle->idle (handle));
			usleep (5000);
		}
		assert (host.requests == round && !host.closed);
		// The initial request precedes the peer's ready notification.
		for (int n = 0; n < 25; ++n) { ui->run (ui); usleep (5000); }
		ui->hide (ui);
		ui->hide (ui);
		no_child ();
	}
	unsetenv ("DISPLAY");
	ui->show (ui);
	int done = 0;
	for (int i = 0; i < 800 && !done; ++i) { done = idle->idle (handle); usleep (5000); }
	assert (done && host.closed == 1);
	d->cleanup (handle);
	no_child ();
	dlclose (lib);
	return 0;
}
