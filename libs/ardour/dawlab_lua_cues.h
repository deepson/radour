/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include "lua/lua.h"

namespace ARDOUR {
class Session;
namespace DawlabLua {
void bind (lua_State*);
void set_session (lua_State*, Session*);
}
}
