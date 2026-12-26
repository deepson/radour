// SPDX-License-Identifier: GPL-3.0-or-later
#include "live.h"
#include <gtk/gtk.h>
#include <dlfcn.h>
#include <filesystem>
#include <poll.h>
#include <stdexcept>
#include <string>

using namespace eq_live;

struct Editor {
	Setup setup;
	LV2_URID_Map mapper {&setup, Setup::map};
	LV2_Feature feature {LV2_URID__map, &mapper};
	const LV2_Feature* features[2] {&feature, nullptr};
	GtkWidget* window = gtk_window_new (GTK_WINDOW_TOPLEVEL);
	GtkWidget* scales[64] {};
	const LV2UI_Descriptor* ui = nullptr;
	LV2UI_Handle handle = nullptr;
	bool updating = false, closing = false, first_fft = true;
	float last[64] {};
	uint64_t pending = 0;
	GIOChannel* io = nullptr;
	guint writable_watch = 0;

	// While the host's UI loop is busy, retain the latest change per knob.
	// An OUT watch exists only for backpressure, never as an idle poll.
	static gboolean flush (GIOChannel*, GIOCondition, gpointer data) {
		auto& e = *static_cast<Editor*> (data);
		for (unsigned i = 0; i < 64 && e.pending; ++i) {
			auto bit = uint64_t (1) << i;
			if (!(e.pending & bit)) continue;
			if (!post (channel, Op::port, i, 4, 0, &e.last[i])) {
				if (errno == EAGAIN || errno == EINTR) return TRUE;
				_exit (4);
			}
			e.pending &= ~bit;
		}
		e.writable_watch = 0;
		return FALSE;
	}

	static void write (LV2UI_Controller ctx, uint32_t port, uint32_t size, uint32_t format, const void* data)
	{
		auto& e = *static_cast<Editor*> (ctx);
		if (!data || e.closing || e.updating) return;
		if (!format && size == 4) {
			float v;
			memcpy (&v, data, 4);
			if (!writable (port, v)) return;
			if (e.pending || !post (channel, Op::port, port, 4, 0, &v)) {
				if (!e.pending && errno != EAGAIN && errno != EINTR) _exit (4);
				e.last[port] = v;
				e.pending |= uint64_t (1) << port;
				if (!e.writable_watch) e.writable_watch = g_io_add_watch (e.io, G_IO_OUT, flush, &e);
			}
			return;
		} else if (format != e.setup.ids[Transfer] || port != 62 || !e.setup.command (data, size)) return;
		if (!post (channel, Op::port, port, size, format, data)) _exit (4);
	}

	void vendor () {
		std::string dir = std::filesystem::canonical ("/proc/self/exe").parent_path ().string () + "/gui/";
		void* lib = dlopen ((dir + "eq10q_gui.so").c_str (), RTLD_NOW | RTLD_LOCAL);
		if (!lib) throw std::runtime_error (dlerror ());
		auto get = reinterpret_cast<LV2UI_DescriptorFunction> (dlsym (lib, "lv2ui_descriptor"));
		if (!get || !(ui = get (0)) || strcmp (ui->URI, native_ui) || !ui->instantiate || !ui->cleanup || !ui->port_event)
			throw std::runtime_error ("wrong LV2UI descriptor");
		LV2UI_Widget widget = nullptr;
		handle = ui->instantiate (ui, plugin, dir.c_str (), write, this, &widget, features);
		if (!handle || !widget || !GTK_IS_WIDGET (widget)) throw std::runtime_error ("missing GtkUI");
		gtk_container_add (GTK_CONTAINER (window), GTK_WIDGET (widget));
	}

	static void changed (GtkRange* r, gpointer data) {
		auto& e = *static_cast<Editor*> (data);
		if (e.updating) return;
		for (auto& p : ports) {
			if (e.scales[p.index] != GTK_WIDGET (r)) continue;
			float value = gtk_range_get_value (r);
			write (&e, p.index, 4, 0, &value);
		}
	}

	void generic () {
		gtk_window_set_default_size (GTK_WINDOW (window), 520, 600);
		auto* scroller = gtk_scrolled_window_new (nullptr, nullptr);
		gtk_container_add (GTK_CONTAINER (window), scroller);
		auto* box = gtk_vbox_new (FALSE, 2);
		gtk_scrolled_window_add_with_viewport (GTK_SCROLLED_WINDOW (scroller), box);
		for (auto& p : ports) {
			auto* row = gtk_hbox_new (FALSE, 6);
			gtk_box_pack_start (GTK_BOX (box), row, FALSE, FALSE, 0);
			gtk_box_pack_start (GTK_BOX (row), gtk_label_new (p.symbol), FALSE, FALSE, 0);
			auto* r = scales[p.index] = gtk_hscale_new_with_range (p.low, p.high, p.discrete ? 1 : (p.high - p.low) / 1000.);
			gtk_scale_set_digits (GTK_SCALE (r), p.discrete ? 0 : 3);
			gtk_range_set_value (GTK_RANGE (r), p.initial);
			gtk_box_pack_end (GTK_BOX (row), r, TRUE, TRUE, 0);
			g_signal_connect (r, "value-changed", G_CALLBACK (changed), this);
		}
	}

	bool port_event (const Packet& p) {
		const auto& h = p.h;
		if (!h.format && h.size == 4 && h.index < 64) {
			float v;
			memcpy (&v, p.data, 4);
			if (!std::isfinite (v)) return false;
			updating = true;
			if (ui) ui->port_event (handle, h.index, 4, 0, &v);
			else if (scales[h.index]) gtk_range_set_value (GTK_RANGE (scales[h.index]), v);
			updating = false;
			if (tracing () && h.index == 2) fprintf (stderr, "EQ9 control %.4f\n", v);
			return true;
		}
		if (!ui || h.index != 61 || h.format != setup.ids[Transfer] || !setup.reply (p.data, h.size)) return false;
		ui->port_event (handle, h.index, h.size, h.format, p.data);
		if (tracing ()) {
			LV2_Atom_Object obj;
			memcpy (&obj, p.data, sizeof obj);
			if (obj.body.otype == setup.ids[Rate]) {
				double hz;
				memcpy (&hz, p.data + h.size - sizeof hz, sizeof hz);
				fprintf (stderr, "EQ9 rate %.0f\n", hz);
			} else if (first_fft) {
				fprintf (stderr, "EQ9 spectrum %u\n", h.size);
				first_fft = false;
			}
		}
		return true;
	}

	// Opt-in observation for the isolated XTest fixture. Never synthesize input here.
	static void coordinates (GtkWidget* w, gpointer data) {
		auto& editor = *static_cast<Editor*> (data);
		auto* window = editor.window;
		auto report = [window] (GtkWidget* t, const char* key) {
			int x, y;
			if (gtk_widget_translate_coordinates (t, window, t->allocation.width/2, t->allocation.height/2, &x, &y))
				fprintf (stderr, "EQ9 target %s %d %d\n", key, x, y);
		};
		if (w == editor.scales[2]) report (w, "slider");
		gchar* tip = gtk_widget_get_tooltip_text (w);
		if (tip && !strcmp (tip, "Adjust the output gain")) report (w, "gain");
		g_free (tip);
		if (GTK_IS_VBOX (w)) {
			GList* list = gtk_container_get_children (GTK_CONTAINER (w));
			if (g_list_length (list) == 5 && GTK_IS_DRAWING_AREA (list->data) &&
			    GTK_IS_DRAWING_AREA (g_list_nth_data (list, 1)) && GTK_IS_ALIGNMENT (g_list_nth_data (list, 2)) &&
			    GTK_IS_ALIGNMENT (g_list_nth_data (list, 3)) && GTK_IS_DRAWING_AREA (g_list_nth_data (list, 4)))
				report (GTK_WIDGET (list->data), "rta");
			g_list_free (list);
		}
		if (GTK_IS_CONTAINER (w)) gtk_container_foreach (GTK_CONTAINER (w), coordinates, data);
	}

	static gboolean drain (GIOChannel*, GIOCondition, gpointer data) {
		auto& e = *static_cast<Editor*> (data);
		Packet pkt;
		for (int i = 0; i < 128; ++i) {
			int status = pkt.receive (channel);
			if (!status) return TRUE;
			if (status < 0) break;
			if (pkt.h.op == Op::show) {
				gtk_widget_show_all (e.window);
				gtk_window_present (GTK_WINDOW (e.window));
				if (tracing ()) coordinates (e.window, &e);
				if (tracing ()) fprintf (stderr, "EQ9 shown %s pid=%ld\n", e.ui ? "native" : "generic", (long)getpid ());
			} else if (pkt.h.op != Op::port || !e.port_event (pkt)) break;
			if (i == 127) return TRUE;
		}
		gtk_main_quit ();
		return FALSE;
	}

	static gboolean close_window (GtkWidget*, GdkEvent*, gpointer data) {
		auto& e = *static_cast<Editor*> (data);
		e.closing = true;
		post (channel, Op::closed);
		gtk_main_quit ();
		return TRUE;
	}

	void run (bool basic) {
		pollfd p {channel, POLLIN, 0};
		Packet msg;
		if (poll (&p, 1, 2000) != 1 || msg.receive (channel) != 1 || msg.h.op != Op::setup ||
		    msg.h.size != sizeof setup) throw std::runtime_error ("missing LV2 setup");
		memcpy (&setup, msg.data, sizeof setup);
		setup.title[sizeof setup.title - 1] = 0;
		std::string title = g_utf8_validate (setup.title, -1, nullptr) && *setup.title ? setup.title : "EQ10Q Stereo";
		if (basic) title += " • Generic Controls";
		gtk_window_set_title (GTK_WINDOW (window), title.c_str ());
		gtk_window_set_role (GTK_WINDOW (window), basic ? "eq10q-generic" : "eq10q-editor");
		io = g_io_channel_unix_new (channel);
		if (basic) generic ();
		else vendor ();
		g_signal_connect (window, "delete-event", G_CALLBACK (close_window), this);
		g_io_add_watch (io, GIOCondition (G_IO_IN | G_IO_HUP | G_IO_ERR), drain, this);
		if (post (channel, Op::ready)) gtk_main ();
		g_io_channel_unref (io);
		closing = true;
		if (ui) ui->cleanup (handle);
		gtk_widget_destroy (window);
	}
};

int main (int argc, char** argv) try {
	int type;
	socklen_t len = sizeof type;
	if (argc != 2 || getsockopt (channel, SOL_SOCKET, SO_TYPE, &type, &len) ||
	    type != SOCK_SEQPACKET || !gtk_init_check (nullptr, nullptr)) return 1;
	Editor editor;
	editor.run (!strcmp (argv[1], "generic"));
	return 0;
} catch (const std::exception& e) {
	fprintf (stderr, "EQ10Q worker: %s\n", e.what ());
	return 2;
}
