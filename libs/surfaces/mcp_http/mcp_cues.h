/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <atomic>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

class BaseUI;
namespace ARDOUR { class Session; }
namespace PBD { class EventLoop; }

namespace ArdourSurface {

struct CueQuery {
	std::string track;
	std::string cue_id; // empty for list
	bool        active_only = false;
	size_t      offset      = 0;
	size_t      limit       = 25;
	std::string if_version;
};

struct CuePage {
	struct Row {
		std::string id, actor, text;
		int64_t     start_ms, end_ms, locate_ms;
		bool        active;
	};
	std::vector<Row> rows;
	std::string      warning;
	std::string      version;
	size_t           count         = 0;
	int64_t          playhead_ms   = 0;
	int64_t          lead_ms       = 0;
	int64_t          offset_ms     = 0;
	int64_t          target_sample = -1;
	bool             auto_play     = false;
	bool             snapshot_only = false;
};

/* Owned by a single MCP server. Only its service thread runs query(). */
class MCPCues
{
public:
	MCPCues (ARDOUR::Session&, PBD::EventLoop*, const std::atomic<bool>&);
	CuePage query (const CueQuery&) const;
	uint64_t parse_count () const { return _parses.load (); }
	uint64_t filter_count () const { return _filters.load (); }

private:
	struct Activation;
	struct Document;
	struct Selection;
	struct Listing;
	BaseUI*                           _ui;
	ARDOUR::Session*                  _session; // null for snapshot-only hosts
	const std::atomic<bool>&          _running;
	const std::string                 _activation_id;
	std::shared_ptr<const Activation> _headless;
	/* One service thread per server. Serialize accidental concurrent
	 * callers as well. Owner callbacks never acquire this mutex. */
	mutable std::mutex                        _query_lock;
	mutable std::shared_ptr<const Document>   _document;
	mutable std::shared_ptr<const Selection>  _selection;
	mutable std::shared_ptr<const Listing>    _listing;
	mutable std::atomic<uint64_t>             _parses {0}, _filters {0};
};

} // namespace ArdourSurface
