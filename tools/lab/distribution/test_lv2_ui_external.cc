// SPDX-License-Identifier: GPL-3.0-or-later
// Test-only external LV2 UI. Built twice. Only the child links system GTK2.
// The protocol is a single float in either direction for EQ10Q port 2.
#include <cstdio>
#include <sys/socket.h>
#include <unistd.h>

static void send_gain (int fd, float gain)
{
	send (fd, &gain, sizeof (gain), MSG_NOSIGNAL | MSG_DONTWAIT);
}

#ifdef GTK_WORKER
#include <gtk/gtk.h>

static gboolean receive_gain (GIOChannel*, GIOCondition, gpointer slider)
{
	float gain;
	if (recv (STDIN_FILENO, &gain, sizeof (gain), 0) != sizeof (gain)) {
		gtk_main_quit ();
		return FALSE;
	}
	if (gain == 6.f && gtk_widget_get_mapped (GTK_WIDGET (slider))) {
		std::fprintf (stderr, "LV2_TEST_GTK_GAIN_OK pid=%ld\n", (long)getpid ());
	}
	return TRUE;
}

int main ()
{
	if (!g_getenv ("DAWLAB_LV2_SANDBOX") || !gtk_init_check (nullptr, nullptr)) return 1;
	auto* window = gtk_window_new (GTK_WINDOW_TOPLEVEL);
	auto* slider = gtk_hscale_new_with_range (-20., 20., .5);
	gtk_widget_set_size_request (slider, 240, 60);
	gtk_container_add (GTK_CONTAINER (window), slider);
	gtk_widget_show_all (window);
	auto* channel = g_io_channel_unix_new (STDIN_FILENO);
	g_io_add_watch (channel, GIOCondition (G_IO_IN | G_IO_HUP), receive_gain, slider);
	g_io_channel_unref (channel);
	g_signal_connect (slider, "value-changed", G_CALLBACK (+[] (GtkRange* r, gpointer) {
		send_gain (STDIN_FILENO, gtk_range_get_value (r));
	}), nullptr);
	gtk_range_set_value (GTK_RANGE (slider), 6.);
	gtk_main ();
	gtk_widget_destroy (window);
	return 0;
}
#else
#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <spawn.h>
#include <sys/wait.h>
#include <lv2/ui/ui.h>
#include "lv2_external_ui.h"

struct External {
	lv2_external_ui api;
	LV2UI_Write_Function write;
	LV2UI_Controller controller;
	int socket;
	pid_t child;
};

static void run (lv2_external_ui* ui)
{
	auto* self = reinterpret_cast<External*> (ui);
	float gain;
	if (recv (self->socket, &gain, sizeof (gain), MSG_DONTWAIT) == sizeof (gain) && gain == 6.f) {
		self->write (self->controller, 2, sizeof (gain), 0, &gain);
	}
}

static void show (lv2_external_ui* ui)
{
	auto* self = reinterpret_cast<External*> (ui);
	if (self->child) return;
	int pair[2];
	if (socketpair (AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, pair)) return;
	char file[] = "/bank/sapistaEQv2.lv2/test-gtk";
	char* args[] = {file, nullptr};
	posix_spawn_file_actions_t actions;
	posix_spawn_file_actions_init (&actions);
	posix_spawn_file_actions_adddup2 (&actions, pair[1], STDIN_FILENO);
	pid_t pid;
	int result = posix_spawn (&pid, file, &actions, nullptr, args, environ);
	posix_spawn_file_actions_destroy (&actions);
	close (pair[1]);
	if (result) {
		close (pair[0]);
		return;
	}
	self->socket = pair[0];
	self->child = pid;
}

static void hide (lv2_external_ui* ui)
{
	auto* self = reinterpret_cast<External*> (ui);
	if (!self->child) return;
	close (self->socket);
	while (waitpid (self->child, nullptr, 0) < 0 && errno == EINTR) {}
	self->child = 0;
}

static LV2UI_Handle instantiate (const LV2UI_Descriptor*, const char* plugin, const char*,
                                 LV2UI_Write_Function write, LV2UI_Controller controller,
                                 LV2UI_Widget* widget, const LV2_Feature* const* features)
{
	if (!std::getenv ("DAWLAB_LV2_SANDBOX") || std::strcmp (plugin, "http://eq10q.sourceforge.net/eq/eq10qs")) return nullptr;
	for (; *features; ++features) {
		if (!std::strcmp ((*features)->URI, LV2_EXTERNAL_UI_URI) && (*features)->data) {
			auto* self = new External {{run, show, hide}, write, controller, -1, 0};
			*widget = &self->api;
			return self;
		}
	}
	return nullptr;
}

static void cleanup (LV2UI_Handle handle)
{
	auto* self = static_cast<External*> (handle);
	hide (&self->api);
	delete self;
}

static void event (LV2UI_Handle handle, uint32_t port, uint32_t size, uint32_t format, const void* data)
{
	auto* self = static_cast<External*> (handle);
	if (self->child && port == 2 && size == sizeof (float) && !format) {
		send_gain (self->socket, *static_cast<const float*> (data));
	}
}

LV2_SYMBOL_EXPORT const LV2UI_Descriptor* lv2ui_descriptor (uint32_t index)
{
	static const LV2UI_Descriptor desc {"urn:dawlab:test:external", instantiate, cleanup, event, nullptr};
	return index ? nullptr : &desc;
}
#endif
