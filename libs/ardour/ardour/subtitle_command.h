/* DAW Lab. SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <memory>
#include <string>
#include "ardour/libardour_visibility.h"
#include "pbd/command.h"
#include "pbd/xml++.h"

namespace ARDOUR {
class Session;

/* Session owns both the embedded document and its history. Neither holds an
 * Editor, a file handle, or a reference to a track. A settings delta always
 * reuses the active document, including when restoring saved history. */
class LIBARDOUR_API SubtitleCommand final : public PBD::Command
{
public:
	~SubtitleCommand () override { drop_references (); }

	static bool commit (Session&, std::unique_ptr<XMLNode> next, bool settings_only, const std::string& label);
	// Native and surface histories have separate owners. Caller holds
	// Session::StateProtector up to the first application. A successful
	// no-op leaves the output empty.
	static bool prepare (Session&, std::unique_ptr<XMLNode>, bool settings_only, std::unique_ptr<SubtitleCommand>&);
	static SubtitleCommand* restore (Session&, const XMLNode&);

	void operator() () override;
	void undo () override { (*this) (); }
	XMLNode& get_state () const override;

private:
	SubtitleCommand (Session&, std::unique_ptr<XMLNode>, bool, const std::string&);
	Session& _session;
	std::unique_ptr<XMLNode> _other;
	bool _settings_only;
	std::string _expected;
};
} // namespace ARDOUR
