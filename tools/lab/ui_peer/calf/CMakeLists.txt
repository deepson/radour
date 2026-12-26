# SPDX-License-Identifier: GPL-3.0-or-later
# CMake is run on the private source copy. No install or DSP targets.
cmake_minimum_required(VERSION 3.17)
project(calf VERSION 0.90.9 LANGUAGES CXX)
find_package(PkgConfig REQUIRED)
pkg_check_modules(GUI REQUIRED IMPORTED_TARGET gtk+-2.0 expat fluidsynth)
set(USE_LV2 ON)
set(USE_LV2_GUI ON)
set(ENABLE_EXPERIMENTAL ON)
set(VERSION "${PROJECT_VERSION}")
# The peer starts in its own directory. Keep both GTK RC and XML relocatable.
set(CMAKE_INSTALL_PREFIX "/proc/self/cwd")
configure_file(config.h.cmake.in config.h)
add_library(calflv2gui MODULE
    src/gui.cpp src/gui_config.cpp src/gui_controls.cpp src/ctl_curve.cpp
    src/ctl_keyboard.cpp src/ctl_knob.cpp src/ctl_led.cpp src/ctl_tube.cpp
    src/ctl_vumeter.cpp src/ctl_frame.cpp src/ctl_fader.cpp src/ctl_buttons.cpp
    src/ctl_notebook.cpp src/ctl_meterscale.cpp src/ctl_combobox.cpp src/ctl_tuner.cpp
    src/ctl_phasegraph.cpp src/ctl_pattern.cpp src/metadata.cpp src/giface.cpp
    src/plugin_gui_window.cpp src/preset.cpp src/preset_gui.cpp src/lv2gui.cpp
    src/osctl.cpp src/utils.cpp src/ctl_linegraph.cpp src/drawingutils.cpp)
set_target_properties(calflv2gui PROPERTIES CXX_STANDARD 11 CXX_STANDARD_REQUIRED ON SKIP_BUILD_RPATH ON)
target_include_directories(calflv2gui PRIVATE "${CMAKE_CURRENT_BINARY_DIR}" src)
target_compile_options(calflv2gui PRIVATE -O1 -Wno-deprecated-declarations -fvisibility=hidden
    -fvisibility-inlines-hidden "-ffile-prefix-map=${CMAKE_CURRENT_SOURCE_DIR}=.")
target_link_libraries(calflv2gui PRIVATE PkgConfig::GUI)
target_link_options(calflv2gui PRIVATE -Wl,-z,now,-z,relro,-z,defs,-z,nodelete)
