// SPDX-License-Identifier: GPL-3.0-or-later
/* Synthetic Suil wrapper and in-process LV2 descriptor. No GTK, X11 or plugin. */
#define _GNU_SOURCE
#include <lv2/ui/ui.h>
#include <suil/suil.h>

#ifdef PROBE_WRAPPER
#include "suil_internal.h"

static int
wrap (SuilWrapper* wrapper, SuilInstance* instance)
{
	instance->host_widget = instance->handle;
	return 0;
}

SuilWrapper*
suil_wrapper_new (SuilHost* host, const char* container, const char* ui,
                  LV2_Feature*** features, unsigned count)
{
	SuilWrapper* wrapper = calloc (1, sizeof (*wrapper));
	if (wrapper) {
		wrapper->wrap = wrap;
	}
	return wrapper;
}
#else
#include <dlfcn.h>
#include <stddef.h>
#include <sys/stat.h>

static int marker;

static LV2UI_Handle
instantiate (const LV2UI_Descriptor* descriptor, const char* uri, const char* bundle,
             LV2UI_Write_Function write, LV2UI_Controller controller, LV2UI_Widget* widget,
             const LV2_Feature* const* features)
{
	*widget = NULL;
	return &marker;
}

static void
cleanup (LV2UI_Handle handle)
{
}

/* dlopen(NULL) finds this exported test descriptor in the probe executable. */
const LV2UI_Descriptor*
lv2ui_descriptor (uint32_t index)
{
	static const LV2UI_Descriptor descriptor = {
		.URI = "urn:lab:ui", .instantiate = instantiate, .cleanup = cleanup
	};
	return index ? NULL : &descriptor;
}

int
main (int argc, char** argv)
{
	Dl_info info;
	struct stat loaded, expected;
	if (argc != 2 || !dladdr ((void*) suil_instance_new, &info) ||
	    stat (info.dli_fname, &loaded) || stat (argv[1], &expected) ||
	    loaded.st_dev != expected.st_dev || loaded.st_ino != expected.st_ino) {
		return 2;
	}
	SuilHost* host = suil_host_new (NULL, NULL, NULL, NULL);
	SuilInstance* instance = suil_instance_new (host, NULL, LV2_UI__GtkUI, "urn:lab:plugin",
	                                           "urn:lab:ui", LV2_UI__X11UI, "./", NULL, NULL);
	int status = !instance ? 3 : (suil_instance_get_widget (instance) != &marker);
	suil_instance_free (instance);
	suil_host_free (host);
	return status;
}
#endif
