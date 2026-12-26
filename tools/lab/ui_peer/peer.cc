// SPDX-License-Identifier: GPL-3.0-or-later
#include "protocol.h"
#include <gtk/gtk.h>
#include <lv2/ui/ui.h>
#include <dlfcn.h>

using namespace eq;
constexpr int channel = 3;

static void post (const Message& msg)
{
	if (!msg.send_to (channel)) _exit (3);
}

// Let EQ10Q's own 100 ms redraw callback consume queued port events.
static void pump ()
{
	const gint64 until = g_get_monotonic_time () + 250000;
	do {
		g_main_context_iteration (nullptr, FALSE);
		g_usleep (1000);
	} while (g_get_monotonic_time () < until);
}

static void find_gain (GtkWidget* widget, gpointer result)
{
	gchar* tip = gtk_widget_get_tooltip_text (widget);
	if (tip && !strcmp (tip, "Adjust the output gain")) *static_cast<GtkWidget**> (result) = widget;
	g_free (tip);
	if (GTK_IS_CONTAINER (widget)) gtk_container_foreach (GTK_CONTAINER (widget), find_gain, result);
}

// The pinned Gtkmm UI uses a custom drawing area for RTA with no GTK label.
// Match its five-child FFT box (RTA, Spec, two alignments and Hold).
static void find_rta (GtkWidget* widget, gpointer result)
{
	if (GTK_IS_VBOX (widget)) {
		GList* list = gtk_container_get_children (GTK_CONTAINER (widget));
		if (g_list_length (list) == 5 && GTK_IS_DRAWING_AREA (list->data) &&
		    GTK_IS_DRAWING_AREA (g_list_nth_data (list, 1)) && GTK_IS_ALIGNMENT (g_list_nth_data (list, 2)) &&
		    GTK_IS_ALIGNMENT (g_list_nth_data (list, 3)) && GTK_IS_DRAWING_AREA (g_list_nth_data (list, 4))) {
			auto** target = static_cast<GtkWidget**> (result);
			check (!*target, "ambiguous RTA widget");
			*target = GTK_WIDGET (list->data);
		}
		g_list_free (list);
	}
	if (GTK_IS_CONTAINER (widget)) gtk_container_foreach (GTK_CONTAINER (widget), find_rta, result);
}

struct Editor {
	IDs ids;
	GtkWidget* window = gtk_window_new (GTK_WINDOW_TOPLEVEL);
	GtkWidget* box = nullptr;
	GtkWidget* knob = nullptr;
	GtkWidget* scales[64] {};
	const LV2UI_Descriptor* ui = nullptr;
	LV2UI_Handle handle = nullptr;
	bool updating = false;
	unsigned controls = 0;

	static void write (LV2UI_Controller controller, uint32_t port, uint32_t size, uint32_t format, const void* data)
	{
		auto& e = *static_cast<Editor*> (controller);
		if (!data || port >= 64) _exit (4);
		if (!format && size == sizeof (float)) {
			Message msg {Op::value, port};
			memcpy (&msg.value, data, size);
			post (msg);
		} else if (format == e.ids.transfer && port == control && size <= sizeof (Message::data)) {
			Message msg {Op::atom, port};
			msg.size = size;
			memcpy (msg.data, data, size);
			post (msg);
		} else _exit (5);
	}

	void vendor ()
	{
		// Keep the DSO mapped until process exit. GTK registers types globally.
		void* lib = dlopen ("/editor/gui/eq10q_gui.so", RTLD_NOW | RTLD_LOCAL);
		if (!lib) throw std::runtime_error (dlerror ());
		auto get = reinterpret_cast<LV2UI_DescriptorFunction> (dlsym (lib, "lv2ui_descriptor"));
		check (get, "missing LV2UI descriptor");
		ui = get (0);
		check (ui && !strcmp (ui->URI, ui_uri) && ui->instantiate && ui->cleanup && ui->port_event, "wrong EQ10Q UI");
		LV2UI_Widget widget = nullptr;
		// EQ10Q resolves icons/ and knobs/ alongside the UI binary.
		handle = ui->instantiate (ui, dsp_uri, "/editor/gui/", write, this, &widget, ids.features);
		check (handle && widget && GTK_IS_WIDGET (widget), "no GtkUI widget");
		check (mapped ("/editor/gui/eq10q_gui.so") && mapped ("/editor/gui/private/libgtkmm-2.4") &&
		       mapped ("/editor/gui/private/libgdkmm-2.4"), "wrong UI dependency origin");
		gtk_container_add (GTK_CONTAINER (window), GTK_WIDGET (widget));
		find_gain (GTK_WIDGET (widget), &knob);
		check (knob, "cannot locate the EQ10Q output knob");
		gtk_window_set_title (GTK_WINDOW (window), "EQ10Q Stereo");
	}

	void generic ()
	{
		check (!mapped ("eq10q_gui.so") && !mapped ("libgtkmm"), "unclean fallback");
		gtk_window_set_title (GTK_WINDOW (window), "EQ10Q • Generic Controls");
		gtk_window_set_default_size (GTK_WINDOW (window), 480, 600);
		auto* scroller = gtk_scrolled_window_new (nullptr, nullptr);
		gtk_container_add (GTK_CONTAINER (window), scroller);
		box = gtk_vbox_new (FALSE, 2);
		gtk_scrolled_window_add_with_viewport (GTK_SCROLLED_WINDOW (scroller), box);
	}

	static void changed (GtkRange* range, gpointer data)
	{
		auto& self = *static_cast<Editor*> (data);
		if (self.updating) return;
		for (unsigned i = 0; i < 64; ++i)
			if (self.scales[i] == GTK_WIDGET (range))
				post ({Op::value, i, static_cast<float> (gtk_range_get_value (range))});
	}

	void parameter (const Message& msg)
	{
		if (ui) {
			ui->port_event (handle, msg.port, sizeof msg.value, 0, &msg.value);
			return;
		}
		auto*& scale = scales[msg.port];
		if (msg.op == Op::init) {
			check (!scale && msg.name[63] == 0 && msg.low < msg.high, "invalid generic control");
			auto* row = gtk_hbox_new (FALSE, 6);
			gtk_box_pack_start (GTK_BOX (box), row, FALSE, FALSE, 0);
			gtk_box_pack_start (GTK_BOX (row), gtk_label_new (msg.name), FALSE, FALSE, 0);
			scale = gtk_hscale_new_with_range (msg.low, msg.high, msg.discrete ? 1. : (msg.high - msg.low) / 200.);
			gtk_scale_set_digits (GTK_SCALE (scale), msg.discrete ? 0 : 3);
			gtk_box_pack_end (GTK_BOX (row), scale, TRUE, TRUE, 0);
			g_signal_connect (scale, "value-changed", G_CALLBACK (changed), this);
			if (msg.port == gain) knob = scale;
			++controls;
		}
		check (scale, "uninitialized control");
		updating = true;
		gtk_range_set_value (GTK_RANGE (scale), msg.value);
		updating = false;
	}

	void step (bool up)
	{
		pump ();
		check (knob && gtk_widget_get_mapped (knob), "output control not mapped");
		if (!ui) {
			auto* range = GTK_RANGE (knob);
			gtk_range_set_value (range, gtk_range_get_value (range) + (up ? 0.2 : -0.2));
			return;
		}
		// Dispatch to the real KnobWidget2. No access to its private value.
		auto* event = gdk_event_new (GDK_SCROLL);
		event->scroll.window = GDK_WINDOW (g_object_ref (gtk_widget_get_window (knob)));
		event->scroll.direction = up ? GDK_SCROLL_UP : GDK_SCROLL_DOWN;
		event->scroll.send_event = TRUE;
		gtk_widget_event (knob, event);
		gdk_event_free (event);
	}

	void toggle ()
	{
		GtkWidget* rta = nullptr;
		find_rta (window, &rta);
		check (rta && gtk_widget_get_mapped (rta), "RTA button not mapped");
		auto* event = gdk_event_new (GDK_BUTTON_RELEASE);
		event->button.window = GDK_WINDOW (g_object_ref (gtk_widget_get_window (rta)));
		GtkAllocation rect;
		gtk_widget_get_allocation (rta, &rect);
		event->button.x = rect.width / 2.;
		event->button.y = rect.height / 2.;
		event->button.button = 1;
		event->button.send_event = TRUE;
		gtk_widget_event (rta, event);
		gdk_event_free (event);
	}

	void run ()
	{
		for (;;) {
			g_main_context_iteration (nullptr, FALSE);
			pollfd input {channel, POLLIN, 0};
			if (poll (&input, 1, 5) == 0) continue;
			Message msg = Message::receive (channel, 1000);
			switch (msg.op) {
			case Op::init: case Op::value: parameter (msg); break;
			case Op::toggle: toggle (); break;
			case Op::atom: case Op::spectrum:
				check (ui && msg.port == notify, "unexpected notification");
				msg.as_object (ids, msg.op == Op::atom ? ids.response : ids.spectrum);
				ui->port_event (handle, notify, msg.size, ids.transfer, msg.data);
				if (msg.op == Op::spectrum) pump ();
				break;
			case Op::show:
				gtk_widget_show_all (window);
				pump ();
				check (knob && gtk_widget_get_mapped (knob) && gtk_widget_get_mapped (window) &&
				       gdk_window_is_viewable (gtk_widget_get_window (window)), "invisible UI");
				check (ui || controls == 54, "incomplete fallback");
				post ({Op::ready, controls, static_cast<float> (getpid ())});
				break;
			case Op::up: case Op::down: step (msg.op == Op::up); break;
			case Op::drop: _exit (37); // simulate an unexpected peer loss
			case Op::quit:
				if (ui) ui->cleanup (handle);
				gtk_widget_destroy (window);
				return;
			default: throw std::runtime_error ("unknown host message");
			}
		}
	}
};

int main (int argc, char** argv) try {
	guard ();
	check (argc == 2 && gtk_init_check (nullptr, nullptr), "cannot initialize GTK2");
	check (mapped ("libgtk-x11-2.0") && !mapped ("libytk") && !mapped ("eq10qs.so"), "wrong toolkit or DSP in UI");
	Editor editor;
	if (!strcmp (argv[1], "generic")) editor.generic ();
	else editor.vendor ();
	editor.run ();
	return 0;
} catch (const std::exception& e) {
	std::cerr << "UI: " << e.what () << std::endl;
	post ({Op::failed});
	return 2;
}
