/* SPDX-License-Identifier: GPL-2.0-or-later */
#pragma once

namespace ARDOUR {

/* ControlProtocolManager identifies protocols by name in both XML formats.
 * The optional surface and the session loader must agree on this key even
 * when the module has been unloaded. */
constexpr char local_mcp_http_name[] = "MCP HTTP Server (Experimental)";

} // namespace ARDOUR
