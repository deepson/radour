// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "pluginterfaces/base/ibstream.h"
#include "pluginterfaces/vst/ivstaudioprocessor.h"
#include "pluginterfaces/vst/ivsteditcontroller.h"
#include "pluginterfaces/vst/ivstparameterchanges.h"
#include "pluginterfaces/gui/iplugview.h"
#include "pluginterfaces/gui/iplugviewcontentscalesupport.h"
#include <atomic>
#include <cstring>
#include <new>

namespace Click {
using namespace Steinberg;
using namespace Steinberg::Vst;
static const TUID cid = INLINE_UID(0x71ac5a39, 0x327f48c1, 0x9fe48e10, 0x5bc2c501);
constexpr ParamID gainId = 101;
inline bool same(const char *a, const char *b) { return a && !std::memcmp(a, b, 16); }
inline bool valid(double v) { return v >= 0. && v <= 1.; }
template<class T> void assign(T *&target, T *p) {
    if (p) p->addRef();
    auto old = target;
    target = p;
    if (old) old->release();
}
}
