// SPDX-License-Identifier: GPL-3.0-or-later
#include "wire.h"
#include <gtk/gtk.h>
#include <gdk/gdkx.h>
#include <dlfcn.h>
#include <poll.h>
#include <filesystem>
#include <stdexcept>
#include <string>

using namespace calf_ui;

struct Editor {
	GtkWidget* window = gtk_window_new (GTK_WINDOW_TOPLEVEL);
	GtkWidget* slider[end] {};
	GtkWidget* knob = nullptr;
	GtkWidget* split = nullptr;
	const LV2UI_Descriptor* ui = nullptr;
	LV2UI_Handle handle = nullptr;
	const LV2_Feature* features[1] {};
	GIOChannel* io = g_io_channel_unix_new (channel);
	bool updating = true;
	Frame changes;
	guint watch = 0;

	static gboolean flush (GIOChannel*, GIOCondition, gpointer data) {
		auto& e = *static_cast<Editor*> (data);
		if (!e.changes.send_to (channel)) {
			if (errno == EAGAIN || errno == EINTR) return TRUE;
			_exit (4);
		}
		e.changes.mask = 0;
		e.watch = 0;
		return FALSE;
	}

	static void write (LV2UI_Controller ctx, uint32_t port, uint32_t size, uint32_t format, const void* data) {
		auto& e = *static_cast<Editor*> (ctx);
		if (e.updating || !data || format || size != sizeof (float)) return;
		float v;
		memcpy (&v, data, sizeof v);
		// Calf's last ratio detent uses a sentinel outside the strict TTL range.
		if (port == threshold + 1 && v == 4294967296.f) v = 20;
		if (!valid (port, v, true)) return;
		e.changes.set (port, v);
		// Calf can emit two value-changed callbacks in one GTK dispatch.
		if (!e.watch)
			e.watch = g_io_add_watch (e.io, G_IO_OUT, flush, &e);
	}

	// Test diagnostics only. Observe the actual GtkRange grouped with the
	// Threshold or Split label in the pinned layout, without changing its value.
	static void find_knob (GtkWidget* w, gpointer data) {
		if (GTK_IS_LABEL (w)) {
			const auto* text = gtk_label_get_text (GTK_LABEL (w));
			if (strcmp (text, "Threshold") && strcmp (text, "Split")) return;
			auto& e = *static_cast<Editor*> (data);
			auto* parent = gtk_widget_get_parent (w);
			auto* list = gtk_container_get_children (GTK_CONTAINER (parent));
			for (auto* i = list; i; i = i->next)
				if (GTK_IS_RANGE (i->data) && !strcmp (G_OBJECT_TYPE_NAME (i->data), "CalfKnob"))
					(!strcmp (text, "Threshold") ? e.knob : e.split) = GTK_WIDGET (i->data);
			g_list_free (list);
		}
		if (GTK_IS_CONTAINER (w)) gtk_container_foreach (GTK_CONTAINER (w), find_knob, data);
	}

	void native () {
		const std::string xml = std::string ("share/calf/gui/") + slug + ".xml";
		if (access (xml.c_str (), R_OK) ||
		    access ("share/calf/styles/Calf_Default/gtk.rc", R_OK))
			throw std::runtime_error (std::string ("missing ") + model + " assets");
		if (std::filesystem::is_symlink ("libcalflv2gui.so")) throw std::runtime_error ("linked GtkUI");
		void* lib = dlopen ("./libcalflv2gui.so", RTLD_NOW | RTLD_LOCAL);
		if (!lib) throw std::runtime_error (dlerror ());
		auto get = reinterpret_cast<LV2UI_DescriptorFunction> (dlsym (lib, "lv2ui_descriptor"));
		if (!get || !(ui = get (0)) || strcmp (ui->URI, "http://calf.sourceforge.net/plugins/gui/gtk2-gui") ||
		    !ui->instantiate || !ui->port_event || !ui->cleanup) throw std::runtime_error ("wrong GtkUI");
		LV2UI_Widget w = nullptr;
		handle = ui->instantiate (ui, plugin, "/proc/self/cwd/", write, this, &w, features);
		if (!handle || !w || !GTK_IS_WIDGET (w)) throw std::runtime_error ("missing GtkUI widget");
		gtk_container_add (GTK_CONTAINER (window), GTK_WIDGET (w));
		if (trace ()) find_knob (GTK_WIDGET (w), this);
	}

	static void changed (GtkRange* widget, gpointer data) {
		auto& e = *static_cast<Editor*> (data);
		for (unsigned i = first; i < end; ++i) {
			if (e.slider[i] != GTK_WIDGET (widget)) continue;
			float v = gtk_range_get_value (widget);
			write (&e, i, sizeof v, 0, &v);
		}
	}

	void generic () {
		auto* box = gtk_vbox_new (FALSE, 2);
		gtk_window_set_default_size (GTK_WINDOW (window), 460, 400);
		gtk_container_add (GTK_CONTAINER (window), box);
		for (unsigned i = first; i < end; ++i) {
			auto& p = inputs[i - first];
			if (!p.name) continue;
			auto* row = gtk_hbox_new (FALSE, 4);
			gtk_box_pack_start (GTK_BOX (box), row, TRUE, TRUE, 0);
			gtk_box_pack_start (GTK_BOX (row), gtk_label_new (p.name), FALSE, FALSE, 0);
			auto* range = slider[i] = gtk_hscale_new_with_range (p.lo, p.hi, p.discrete ? 1 : (p.hi - p.lo) / 1000.);
			gtk_scale_set_digits (GTK_SCALE (range), p.discrete ? 0 : 6);
			gtk_range_set_value (GTK_RANGE (range), p.initial);
			gtk_box_pack_end (GTK_BOX (row), range, TRUE, TRUE, 0);
			g_signal_connect (range, "value-changed", G_CALLBACK (changed), this);
		}
		knob = slider[threshold];
	}

	void update (const Frame& f) {
		updating = true;
		for (unsigned i = first; i < end; ++i) {
			if (!(f.mask & (1u << i))) continue;
			if (ui) ui->port_event (handle, i, sizeof (float), 0, &f.value[i]);
			else if (slider[i]) gtk_range_set_value (GTK_RANGE (slider[i]), f.value[i]);
			if (trace () && i == threshold && knob)
				fprintf (stderr, "%s control %.9g range %.9g\n", prefix, f.value[i], gtk_range_get_value (GTK_RANGE (knob)));
		}
		updating = false;
	}

	void present () {
		gtk_widget_show_all (window);
		gtk_window_present (GTK_WINDOW (window));
		if (trace ()) {
			int x = -1, y = -1;
			if (knob) gtk_widget_translate_coordinates (knob, window, knob->allocation.width / 2,
			                                            knob->allocation.height / 2, &x, &y);
			fprintf (stderr, "%s shown %s pid=%ld xid=%lu xy=%d,%d\n", prefix, ui ? "native" : "generic",
			         (long)getpid (), GDK_WINDOW_XID (gtk_widget_get_window (window)), x, y);
			if (split && gtk_widget_translate_coordinates (split, window, split->allocation.width / 2,
			                                              split->allocation.height / 2, &x, &y))
				fprintf (stderr, "%s split xy=%d,%d\n", prefix, x, y);
		}
	}

	static gboolean drain (GIOChannel*, GIOCondition, gpointer data) {
		auto& e = *static_cast<Editor*> (data);
		for (int n = 0; n < 64; ++n) {
			Frame f;
			int status = f.read_from (channel, false);
			if (!status) return TRUE;
			if (status < 0 || (f.op != Op::update && f.op != Op::present)) {
				gtk_main_quit ();
				return FALSE;
			}
			if (f.op == Op::present) e.present ();
			else e.update (f);
		}
		return TRUE;
	}

	static gboolean close_ui (GtkWidget*, GdkEvent*, gpointer) {
		Frame {Op::closed}.send_to (channel);
		gtk_main_quit ();
		return TRUE;
	}

	void run (bool basic) {
		char title[256];
		pollfd p {channel, POLLIN, 0};
		if (poll (&p, 1, 2000) != 1 || recv (channel, title, sizeof title, MSG_TRUNC) != sizeof title)
			throw std::runtime_error ("missing title");
		title[sizeof title - 1] = 0;
		std::string name = *title && g_utf8_validate (title, -1, nullptr) ? title : std::string ("Calf ") + model;
		if (basic) name += " • Generic Controls";
		gtk_window_set_title (GTK_WINDOW (window), name.c_str ());
		gtk_window_set_role (GTK_WINDOW (window), (std::string (slug) + (basic ? "-generic" : "-editor")).c_str ());
		if (basic) generic ();
		else native ();
		updating = false;
		g_signal_connect (window, "delete-event", G_CALLBACK (close_ui), this);
		g_io_add_watch (io, GIOCondition (G_IO_IN | G_IO_ERR | G_IO_HUP), drain, this);
		if (Frame {Op::ready}.send_to (channel)) gtk_main ();
		updating = true;
		g_io_channel_unref (io);
		if (ui) ui->cleanup (handle);
		gtk_widget_destroy (window);
	}
};

int main (int argc, char** argv) try {
	int type;
	socklen_t len = sizeof type;
	if (argc != 2 || getsockopt (channel, SOL_SOCKET, SO_TYPE, &type, &len) ||
	    type != SOCK_SEQPACKET ||
	    !std::filesystem::equivalent (".", std::filesystem::canonical ("/proc/self/exe").parent_path ()) ||
	    !gtk_init_check (nullptr, nullptr)) return 1;
	Editor editor;
	editor.run (!strcmp (argv[1], "generic"));
	return 0;
} catch (const std::exception& e) {
	fprintf (stderr, "%s peer: %s\n", model, e.what ());
	return 2;
}
