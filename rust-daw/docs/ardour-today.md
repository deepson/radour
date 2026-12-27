# Appendix · Eleven tasks for dubbing an episode in Ardour 9.8

**English** · [Русский](ardour-today.ru.md) <!-- languages -->

This guide covers techniques you can use in an installed copy of Ardour 9.8 and tests worth repeating in the free software fork provisionally called **DAW Lab**. The commands and keyboard shortcuts are for Ardour. Passages about DAW Lab describe the intended behavior of the GPUI interface. The [shared source tree](fork.md) still produces two separate builds. Once GPUI connects to libardour through the adapter process, each task will need to be repeated on a copy of the same session.

Dubbing is one workspace layout in a full DAW. The [parity matrix](parity.md) gives equal weight to recording music, working with MIDI and instruments, and mixing. The proposals below build on existing features. Dropping any feature requires separate approval.

You can try these four techniques in your current project in a few minutes. Use a Latin keyboard layout in the editor. If a plugin window is open, return focus to the editor first.

| Task | What to try |
|---|---|
| Remember what each EQ does | Right-click a single plugin and choose **Rename**. |
| Find automation for a knob quickly | Enable **Edit → Show Automation Lane on Touch**, then touch the knob. |
| Bring up a quiet word | Press **R**, select the word, press **D**, then drag upward inside the selection. |
| Scroll continuously during playback | In **Transport**, enable **Follow Playhead** and **Stationary Playhead**. Press **Ctrl+F**, then **Shift+F**. |

We checked the Ardour 9.8-1 package on Manjaro, the files `/etc/ardour9/ardour.keys` and `/etc/ardour9/ardour.menus`, the manual, and the [9.8 source code](https://github.com/Ardour/ardour/tree/9.8) at commit `22ed8656c253`. These shortcuts use the default Linux profile. Check your own bindings in **Window → Keyboard Shortcuts**. In the [action table](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in), Primary, Secondary, and Tertiary correspond to [Ctrl, Alt, and Shift](https://github.com/Ardour/ardour/blob/9.8/libs/gtkmm2ext/keyboard.cc#L133-L135).

In the last saved editor state, all three toggles in the table were off and the editor mixer strip was visible. Individual sessions may restore a different view. We changed no settings or projects for this check. It did not cover performance measurements, tests of individual video codecs, or gestures in every third-party plugin.

## 1. Delays after recording and crashes in large sessions

**Status still unknown.** The [9.8 release notes](https://ardour.org/news/9.8.html) describe improvements to recording recovery after a crash. They leave open whether the delay of several seconds after Stop or the cause of a particular crash has been fixed.

After recording, Ardour [finishes capture on the tracks](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/session_transport.cc#L1414-L1475) and [requests a state save](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/session_transport.cc#L1649-L1674). The request [reaches the GUI context](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour_ui_dialogs.cc#L196), which calls the [intermediate state save routine](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour_ui_session.cc#L1269-L1274). These are specific places to take measurements. Reproduce the delay before drawing conclusions about its cause.

### How to test with material from an episode while preserving your edit

1. Choose **Session → Snapshot (& switch to new version)…**. A [snapshot](https://manual.ardour.org/working-with-sessions/snapshots/) saves another version of the project that shares the same audio files. If the test involves deleting material, make an independent copy of the session folder.
2. Record ten identical short takes in a small session and ten in a copy of the large session. Keep the audio buffer size the same. For each take, time how long it takes the editor to respond after Stop and, separately, how long it takes to become ready for the next take. Compare the median and the worst result. Note any audio dropouts separately.
3. Repeat the test on the copy without video. In a separate run, open the copy with **Safe Mode: Disable all Plugins** in the [session dialog](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/session_dialog.cc#L242-L259). Change one condition at a time. [Window → Plugin DSP Load](https://manual.ardour.org/ardours-interface/main-menu/Window-menu/) helps identify CPU-intensive effects during playback. Measure UI response time after Stop separately.
4. If Ardour crashes, record the last action, plugin formats and versions, steps to reproduce the crash on the copy, and a stack trace if available. After restarting, check whether the project opens and the last line of dialogue is still there at the correct position.

DAW Lab needs separate tests for recording integrity, editor responsiveness, and time until the next take. Results can differ even under the same audio thread load.

## 2. Naming plugin instances

**Already available.** In the mixer, select one plugin, right-click its row, and choose **Rename**. Enter a name such as “Room hum” or “Soften S sounds” and click **Rename**. Only the selected insert gets a new label. Other instances keep their names. To restore the original name, open the same dialog, click the button to the right of the text, and confirm. See the [processor box guide](https://manual.ardour.org/working-with-plugins/processor-box/).

If the menu item is unavailable, check your selection. The [9.8 menu code](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/processor_box.cc#L2575-L2585) contains an outdated comment about disabling renaming for plugins. The condition itself allows a single ordinary insert, and the [handler](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/processor_box.cc#L3658-L3690) changes both the insert name and the title of its open window. Ardour [shortens the label](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/processor_box.cc#L698-L706) in narrow mode, so put the most useful word first.

DAW Lab should show both the purpose of the instance and the original plugin name so anyone receiving the project can tell which EQ it needs.

## 3. Video, frame rate, subtitles, and a floating monitor

**Partially supported.** Ardour uses harvid for timeline thumbnails and launches Xjadeo as a separate video monitor application. The system we checked had harvid 0.9.1 and Xjadeo 0.8.15 installed. See the [video dependencies](https://manual.ardour.org/video-timeline/setup/) and [monitor startup code](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/video_monitor.cc#L40-L55).

1. Choose **Session → Open Video…** and select one episode. The new video replaces the current one. For a new session without an external timing reference, it can help to enable **Adjust Session Framerate to Match Video Framerate**. This sets the session timecode frame rate. The audio sample rate is set separately. If the project follows external timecode, agree on the timecode format first. See [video operations](https://manual.ardour.org/video-timeline/operations/).
2. An FPS mismatch [triggers a warning and processing continues](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/video_timeline.cc#L458-L515). Automatic adjustment recognizes a limited set of frame rates and resets video pull-up. A mismatch does not necessarily block import, and accurate seeking is not guaranteed for every file. Check sync at distinctive events near the beginning, middle, and end of the episode, including after seeking backward.
3. For a file you have already prepared, use **Reference from Current Location (Previously Transcoded Files Only)**. For a demanding source file, choose **Import/Transcode Video to Session** and reduce the width in **Scale Video**, for example to 1280. This creates a lighter copy from the import dialog. See [mode and size selection in 9.8](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/transcode_video_dialog.cc#L181-L257). This workflow does not let you start editing any original immediately and have a proxy replace it automatically in the background.
4. Open the monitor with **Window → Video Monitor** or **Alt+V**. Enable **View → Video Monitor → Always on Top** to keep it above other windows. In the same menu, turn off **Timecode** and **Frame number** if they get in the way. See the [monitor menu](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.menus.in#L618-L628) and [keyboard shortcut in 9.8](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in#L252).

The import dialogs and [monitor commands](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor_actions.cc#L601-L613) we checked offer no way to select an external SRT/ASS file or a subtitle track in the video container, embed the monitor in the workspace, or switch to a borderless window with rounded corners. The onscreen frame counter and timecode cannot render subtitles. For now, keep the original and make a separate viewing copy with the subtitles burned in. If the translation changes, you will need to recreate that copy.

For DAW Lab, test ASS styles and fonts, overlapping cues, sync at variable frame rates, and preservation of the current time when switching between the proxy and the original. The embedded and floating monitors must show the same frame with the same subtitles.

## 4. Dialogue cue list

**The requirement cuts off at “so that it would be possible to…”.** The only confirmed request is a separate view of the subtitle log. Text editing, role filters, and take statuses are still assumptions.

For a few difficult lines, try this manual workaround. Press **R** and select the time span of the line. Press **Alt+Shift+R** to create a range marker and give it a short name. **Window → Locations** or **Alt+L** opens the list of markers and ranges. To loop the selection, press **]** and then **L**. Press **Tab** to create a single marker at the cursor. See the [Locations window](https://manual.ardour.org/ardours-interface/main-menu/Window-menu/), [marker and range shortcuts](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in#L128-L176), and [loop and window controls](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in#L227-L230).

The Locations list does not sync with the translation file. The proposed prototype would show start time, end time, and text in a table, highlight the current row, and let you click a row to jump to it. This idea needs testing with a voice actor.

## 5. Plugin isolation and Windows VST on Linux

**Ardour itself hosts plugins.** For VST2 and VST3, Ardour uses helper processes for [VST2 scanning](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/plugin_manager.cc#L1489-L1514) and [VST3 scanning](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/plugin_manager.cc#L2261-L2285). During audio processing, an ordinary insert [calls the plugin implementation directly](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/plugin_insert.cc#L1094-L1136). A separate scanner process therefore cannot protect the session if a native effect crashes while running.

For Windows VST2/VST3 plugins on Linux, [yabridge](https://github.com/robbert-vdh/yabridge) provides a compatible wrapper for the Linux host and runs the Windows component through Wine. Instances in [yabridge plugin groups](https://github.com/robbert-vdh/yabridge#plugin-groups) share a process, so one crash can affect several instances. Run separate tests to check that the effect loads, that clicks still hit the right knobs after you move the window, and that you can save the project after a failure. Passing the first test tells you nothing about the other two.

DAW Lab needs independent decisions on Windows VST compatibility and native plugin isolation. Test [host behavior](plugin-host-cache.md) separately from [pin mapping across multiple instances](pins.md), for example with two compressors sharing a vocal sidechain. A critical case is an effect hanging during recording. The dry take must survive, and the project must retain the instance’s parameters and connections after recovery.

## 6. Open automation for the last knob you touched

**Built into the editor.** Enable **Edit → Show Automation Lane on Touch**, open a plugin, and touch a knob such as Threshold. The automation lane for that parameter appears temporarily below the track. Touching a different knob may hide the previous temporary lane. To keep a parameter accessible, select it explicitly with the **A** button in the track header. See the [automation guide](https://manual.ardour.org/automation/) and [lane selection on touch in 9.8](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/route_time_axis.cc#L1754-L1818).

To keep an automatically opened lane visible after adding a point, enable **Edit → Preferences → Editor → Automation edit cancels auto hide**. See the [preference description](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/rc_option_editor.cc#L3461-L3471) and [handling of a new point](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/automation_line.cc#L1820-L1832). To see curves you have already written, use **View → Automation → Toggle All Existing Automation**.

If the lane does not appear, check three things.

* Is the control linked to an automatable parameter? Graph controls and page selectors often exist only in the plugin’s own interface.
* Does the interface tell the host when a gesture starts? Compare the behavior by right-clicking the plugin row and choosing **Edit with generic controls…**. See the [touch signal](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/automation_control.cc#L285-L301) and the [generic editor command](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/processor_box.cc#L4287-L4291).
* For plugins with hundreds of parameters, check **Edit → Preferences → Performance → Limit automatable parameters per plugin**. The [9.8 description of the limit](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/rc_option_editor.cc#L5301-L5321) says it applies to new inserts and when reloading a session. Raising the limit may slow down the interface.

Showing a lane and enabling **Touch** mode serve different purposes. Showing the lane helps you find the parameter. Touch records movements during playback. To inspect a curve without overwriting existing moves, select **Play**. DAW Lab would benefit from a way to pin a lane and a history of recently touched parameters.

## 7. Raise the level of one word without changing the surrounding audio

**The selection acts as a level control for the entire range.** For a first test, pick a quiet line and raise it by 2 dB. Where you make the selection matters.

| Where to drag | What changes | When to use it |
|---|---|---|
| On the waveform of an audio region | The region gain envelope. It moves and copies with the region. | Adjust the original level of a word before track processing. A compressor may partly offset the increase. |
| In the **A → Fader** lane | Track fader automation at that point in time. | Adjust a line in a finished mix while keeping the signal feeding a pre-fader compressor unchanged. |

1. Press **R** (Range). Drag from the start to the end of the word **in the intended lane**. Include a little quiet audio on either side.
2. Keep the selection and press **D** (Draw). The editor [retains the selected time range](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor_mouse.cc#L250-L269) in this mode. Press the left mouse button **inside the shaded area**, away from the boundary and any existing point. Hold the button and drag up or down. A single click can easily add just one point.
3. Ardour adds guard points at the edges and moves the section between them. If the range covers several audio regions, hold **Shift** while dragging on the waveform to limit the edit to the region under the pointer. For the Fader lane, check that **Play** is selected. Press **G** to return to the usual tool.
4. Listen to the word with its neighbors. If the transition sounds abrupt, move the points farther apart at the start and end. At 48 kHz, a gap of 64 samples is about 1.3 ms. That may be too short for a smooth rise on a vowel. For a longer ramp, spread the points out manually.

See [region gain envelopes](https://manual.ardour.org/editing/adjusting-gain/gain-envelopes/), [selection handling in Draw mode](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor_mouse.cc#L1002-L1093), [guard point creation](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor_drag.cc#L6502-L6606), and [lane modes](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/automation_time_axis.cc#L177-L188). DAW Lab could show a vertical handle on the selection with the gain change in dB and two visible edges for adjusting transition lengths.

## 8. Keep the editor, mixer, and processing chain in view

**Several layouts are useful here.**

* **View → Show Editor Mixer** or **Shift+E** displays a single mixer strip for the selected track on the left. Repeat the command to hide it. See the [View menu](https://manual.ardour.org/ardours-interface/main-menu/View-menu/) and the [Shift+E binding](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in#L171).
* **Window → Mixer → Detach** puts the full mixer in a separate window. Use your desktop’s window controls to place the two windows side by side or one above the other. **Attach** returns the mixer to a tab. **Alt+M** shows the mixer. See [window management](https://manual.ardour.org/ardours-interface/main-menu/Window-menu/).
* Right-click one insert and choose **Inline Controls** to show available parameters directly on the strip. For dubbing, it helps to keep the compressor’s Threshold and the de-esser amount visible. The submenu is active when the insert offers suitable controls. See [how the menu is built](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/processor_box.cc#L2476-L2502) and the [action name](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/processor_box.cc#L4224).

These layouts do not let you freely rearrange every panel, line up full effects interfaces horizontally, or embed Xjadeo in the editor. The prototype needs two views of the same project. Recording («Запись») should show a large dialogue cue and video. Mixing («Сведение») should show the editor, mixer, and processing chain for the selected track. Switching views must preserve the selection, zoom, and position.

## 9. Scroll continuously instead of paging through the timeline

**This already works during playback.** Check the settings for **Transport → Follow Playhead** (**Ctrl+F**) and **Transport → Stationary Playhead** (**Shift+F**). Both commands are toggles. If the first is already on, use only the second. At the start of a session, let the playhead reach the middle of the window. The timeline will then scroll underneath it. See the [Transport guide](https://manual.ardour.org/ardours-interface/main-menu/Transport-menu/), [key bindings](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in#L214-L215), and [how the visible range shifts](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor.cc#L5452-L5479).

In this mode, the start of the visible range is recalculated from the transport position and rounded to whole pixels. Animating jumps to markers, zoom changes, or moves to another cue is a separate task. DAW Lab should decouple audio startup from visual movement so a transition never delays auditioning.

## 10. Interface density and icons

**Appearance settings are available.** Start with **Edit → Preferences → Appearance → Size and Scale → GUI and Font scaling**. Then check **Appearance → Colors**. The **Icon Set** selector appears only when Ardour finds multiple sets. See [how available sets are detected](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/rc_option_editor.cc#L2681-L2698) and the [scaling and color sections](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/rc_option_editor.cc#L3108-L3129). In the editor, **Shift+L** toggles the sidebar list and **Shift+P** toggles properties. See the [default interface shortcuts](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in#L191-L230).

For the redesign, compare two interactive prototypes using the same excerpt from an episode. Count the actions needed to find a cue, record a replacement take, bring up one word, and return to the previous view. Separately, check how easy it is to read names, numbers, and recording states at the usual scale. Use the results to choose the layout density and icon set before redesigning every window.

## 11. Apply CPU-intensive effects to many regions at once

**Manual track freezing is available.** For a chain of noise reduction followed by dereverberation, this is the closest practical option once you have finished selecting and editing takes.

1. Save a snapshot of the project. Check the session start and end, including the final fade. Ardour [renders from the start to the end of the session](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/audio_track.cc#L343-L390), even if you have selected a shorter range.
2. Stop the transport and clear any active range selection. In the editor, right-click the waveform or an empty part of the **audio track** and choose **Freeze**. To resume editing, choose **Unfreeze** from the same menu. See the [context menu](https://manual.ardour.org/working-with-tracks/track-context-menu/) and [conditions for enabling the command](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor.cc#L1640-L1661).
3. Listen to the pauses and the tail of the last phrase. Ardour switches the track to a [playlist with a locked region](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/audio_track.cc#L388-L457), disables the processors it has already rendered, and keeps the original playlist. To edit an effect early in the chain, unfreeze the track and render it again.

**Where Freeze stops matters for dubbing.** A change in channel count can prevent freezing. If the chain includes sends, external inserts, returns, or a connected sidechain, rendering may stop before the first such element. See the [editor warnings](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor_ops.cc#L3971-L4022) and [engine checks](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/route.cc#L6009-L6033). You cannot rely on Freeze to stop automatically just after the second effect.

If the CPU-intensive cleanup has been approved but EQ, compression, and sends still need work, keep the cleanup on the original audio track and route it to a separate bus for further processing. Check that the signal is not also going directly to Master. You can then freeze the source track and keep editing the bus. Separate voices need separate signal paths for independent processing.

Two related mechanisms serve other purposes. [Region FX](https://ardour.org/news/9.0.html) belong to a region, and the [region read cache](https://github.com/Ardour/ardour/blob/9.8/libs/ardour/audioregion.cc#L744-L769) serves a specific buffer range. **Edit → Consolidate → Consolidate Range (with processing)** replaces the selected range with the processed result. The default **Alt+Shift+C** shortcut invokes the version **without** processing. See the [command handlers](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/editor_actions.cc#L422-L425) and [key binding](https://github.com/Ardour/ardour/blob/9.8/gtk2_ardour/ardour.keys.in#L249).

**Proposed DAW Lab extension.** Users would select adjacent effects and enable reuse of their output across the whole track. If only a downstream EQ changes, the next export should reuse the cached cleanup. Changes to the source line, an envelope before the group, cleanup parameters, or the sidechain signal must trigger recalculation of the affected sections. Stateful effects need warm-up time and their tails must be included. If the extent of an effect’s influence is unknown, it is safer to recalculate a wider interval or the entire group. Test this by comparing several exports against a forced full render, including edit points, pauses, and tails.
