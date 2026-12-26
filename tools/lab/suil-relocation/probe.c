// SPDX-License-Identifier: GPL-3.0-or-later
/* Two marker modules, an independent LV2 UI descriptor and a headless client. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <lv2/ui/ui.h>
#include <suil/suil.h>

#ifdef MODULE_ID
#include "suil_internal.h"

static int id = MODULE_ID;

SUIL_LIB_EXPORT
int
module_id (void)
{
	return id;
}

static int
wrap (SuilWrapper* wrapper, SuilInstance* instance)
{
	instance->host_widget = &id;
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
#elif defined(INDEPENDENT_UI)
#include "suil_internal.h"
#ifdef DAWLAB_SUIL_ORIGIN
#error "Private Suil loader option leaked into the UI"
#endif

static int marker;

static LV2UI_Handle
instantiate (const LV2UI_Descriptor* descriptor, const char* uri, const char* bundle,
             LV2UI_Write_Function write, LV2UI_Controller controller, LV2UI_Widget* widget,
             const LV2_Feature* const* features)
{
	/* With no override, this separate consumer must retain its own default
	   even when the host already has a different wrapper of the same name. */
	if (!getenv ("SUIL_MODULE_DIR")) {
		void* module = suil_open_module ("suil_x11_in_gtk2");
		if (!module) {
			return NULL;
		}
		int (*read_id) (void) = (int (*) (void)) suil_dlfunc (module, "module_id");
		const int valid = read_id && read_id () == 29;
		dylib_close (module);
		if (!valid) {
			return NULL;
		}
	}
	*widget = NULL;
	return &marker;
}

static void
cleanup (LV2UI_Handle handle)
{
}

LV2_SYMBOL_EXPORT
const LV2UI_Descriptor*
lv2ui_descriptor (uint32_t index)
{
	static const LV2UI_Descriptor descriptor = {
		.URI = "urn:lab:ui", .instantiate = instantiate, .cleanup = cleanup
	};
	return index ? NULL : &descriptor;
}
#else
int
main (int argc, char** argv)
{
	if (argc != 4) {
		return 2;
	}
	SuilHost* host = suil_host_new (NULL, NULL, NULL, NULL);
	SuilInstance* ui = suil_instance_new (host, NULL, LV2_UI__GtkUI, "urn:lab:p",
	                                     "urn:lab:ui", LV2_UI__X11UI, "./", argv[1], NULL);
	int* value = ui ? suil_instance_get_widget (ui) : NULL;
	const int status = value ? 0 : 3;
	if (value) {
		printf ("%d\n", *value);
	}
	suil_instance_free (ui);
	suil_host_free (host);

	const char* dir = getenv ("SUIL_MODULE_DIR");
	const char* dll = getenv ("ARDOUR_DLL_PATH");
	if (!dll || strcmp (dll, argv[2]) || strcmp (dir ? dir : "<unset>", argv[3])) {
		return 4;
	}
	return status;
}
#endif
