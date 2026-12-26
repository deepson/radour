/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <cstdint>
#include <memory>
#include <string>

#include "ardour_dialog.h"

/* A session-owned, silent video preview. No dependency on Ardour's video
 * timeline, transport controls, external players or the audio callback. */
class LabMonitor : public ArdourDialog
{
public:
	explicit LabMonitor (ARDOUR::Session&);
	~LabMonitor () override;

	/* Project captions are the embedded document, never a saved filename. */
	void set_subtitles (const std::string& raw, int64_t offset_ms);

protected:
	void on_show () override;
	void on_hide () override;
	bool on_key_press_event (GdkEventKey*) override;

private:
	struct Impl;
	std::unique_ptr<Impl> _impl;
};
