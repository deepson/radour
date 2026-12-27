# Routing in Radour

**English** · [Русский](ROUTING.ru.md) <!-- languages -->

Press **F4** to open the mixer. Use the Studio example to follow a voice through a bus and a send. For eight separate stereo drum pairs, open Music and find the Octet strip.

## Move a stereo pair and keep a parallel connection

1. Press **Alt+Shift+A** to open the audio matrix. At the top, select tracks (**Дорожки**) as sources and buses (**Шины**) as destinations. Each row represents an output and each column an input. A green dot marks an active connection.
2. Find the first channel of the pair. **Ctrl+click** connects both channels in order. **Ctrl+click** again to disconnect a complete pair. If only one channel is connected, the first **Ctrl+click** adds the missing channel.
3. To move one of two parallel pairs, hold **Ctrl+Alt** and click the first green dot of the old pair. Check the name and channel count at the bottom of the matrix. In the same row, hold **Alt** and click the first input of the new pair. Other destinations stay connected. Press **Esc** before the second click to close the window without making changes.
4. Press **Ctrl+Z** to undo the entire move or **Ctrl+Shift+Z** to redo it. You can also use the arrow keys and **Enter** with the same modifiers.

For a single channel, release **Ctrl**. If the channel has just one destination, you can **Alt+click** the new one directly. This also works in the strip’s input or output quick menu. Right-click the same control to open the matrix for that strip. For wider groups in the full matrix, click **Каналов × 1** (channel count) until you reach the width you need. A group cannot span multiple strips.

You can change and undo active audio connections during playback. Stop the transport before reconfiguring a plugin, resetting its connections or editing MIDI pins. Routing is locked during recording and export. The engine rejects connections that would feed a signal back to its source strip through buses or sends.

## Swap Octet outputs

1. In the mixer, right-click the Octet insert and open **Порты** (Ports). The audio tab shows the instrument’s eight output pairs. The channels that feed the rest of the strip appear at the bottom.
2. Hold **Shift** and click the two bottom outputs of the first pair to swap left and right. Press **Ctrl+Z** to restore the original mapping.
3. On the MIDI tab, check the connection from the strip input to the instrument input. Selecting both ends of the connection again disconnects them. Notes will stop triggering the drums. Undo the change. The engine keeps a separate MIDI thru path to the next insert.
4. Open the audio matrix to check the split. In Music, Octet outputs 1 and 2 feed Kick, and 3 and 4 feed Snare. The remaining pairs feed Closed, Open, Low, Mid, Clap and Crash.

## Process just one of the eight pairs

Insert the mono ACE Compressor after Octet. Open **Порты** (Ports) and enable **Настройка вручную** (Manual configuration). Keep two instances. Connect input 7 to the main input of the first instance and input 8 to the second. Route their outputs to channels 7 and 8 respectively. For every other channel, connect the top input directly to the matching output at the bottom. Each output accepts a single source. A new connection replaces the previous one.

In a wide layout, scroll with **←** and **→** or **Page Up** and **Page Down**. **Home** and **End** take you to either edge. The first pin you select stays highlighted as you scroll. For example, select the input of the last instance and press **Home** to connect it to a source at the start of the layout. Use **Ctrl+Z** to undo a connection and **Ctrl+Shift+Z** to redo it without closing the window.

**Копии** (Instances) shows the current count and the maximum. The editor supports up to 64 instances and a combined total of 512 audio and MIDI pins per insert. A plugin may support fewer instances. Blue detector inputs run from top to bottom, eight per column.

**Сбросить связи** (Reset connections) restores the default mapping for the current instances. Turn off **Настройка вручную** (Manual configuration) to let Ardour choose the number of instances again.

## Route a voice, add reverb and duck the background

1. In Studio, add two stereo buses named Voice and Room, both feeding the master. Insert ACE Reverb on Room. For a dedicated reverb return, set the reverb on Room to fully wet.
2. In the matrix, move the stereo pair from the Nika track (**Ника**) to Voice. Make sure Nika has no direct connection to the master, or the voice will reach it twice.
3. On Voice, click **＋ Плагин** (Add plugin), select **После фейдера** (Post-fader), then **Посыл…** (Send) and Room. The Voice fader now also affects the send level. Adjust the send level to set the amount of reverb.
4. Insert ACE Compressor on the Étude track (**Этюд**). Open **Порты** (Ports), enable **Боковая цепь** (Sidechain), click **Вход 1** (Input 1) and choose Voice under **Посыл до фейдера** (Pre-fader send). Check that the blue input connects to the detector input. Enable **Sidechain** in the compressor itself.
5. For the Studio example, try a threshold of −43 dB, a ratio of 8:1, an attack of 3 ms and a release of 70 ms. The background level should stay steady until the voice comes in, then drop during the spoken line. Adjust by ear for your material.

In the detector input menu, you can add another send from a different strip. Each send has its own level and position in the signal chain. Click a checked source to remove its send. To take the signal from a specific output channel, choose **Напрямую с выхода** (Direct from output) on a free input.

## Find a missing port

Press **Alt+Shift+A** for the audio matrix or **Alt+Shift+M** for MIDI. Select **Устройства** (Devices) or **Приложения** (Applications). After starting an external client, press **F5**. To connect a detector, open its input in **Порты** (Ports) and choose **JACK**. Check the selected source before connecting it.

If the selected row or column moves after **F5**, the selection follows the port. If the port disappears, **Enter** and **Space** are temporarily disabled. Select a cell with the mouse or arrow keys. If the list was empty when the project opened and a refresh finds exactly one saved destination for the selected channel, the matrix highlights it. Press **Enter** to connect.

A hollow circle marks a saved name. When you reopen a project, Radour leaves microphones and external applications disconnected. Bring the port back under its original name, refresh the list and explicitly select it. To clear the reminder while the port is available, disconnect it and save the project. If the device is unavailable, right-click the input or output to open the strip matrix. Hold **Shift** and click **Забыть** (Forget) next to the name. In the detector menu, this button is on the JACK tab. Before disabling the sidechain, remove extra inputs, disconnect sources and clear missing port labels. External connection changes are local and stay out of the undo history.

## Restore a mapping after a reset

Each insert has three slots, **A**, **B** and **C**, at the bottom of **Порты** (Ports). Stop the transport, select an empty slot and click **Сохранить** (Save). A snapshot stores the audio and MIDI maps, thru channels, instance count and configuration mode. Sends, compressor settings and physical connections are separate.

After **Сбросить связи** (Reset connections), select the desired slot and click **Вернуть** (Restore). A check mark means the current mapping matches the snapshot. A dot marks a different saved mapping. To replace or clear a snapshot, hold **Shift** and click the corresponding button. You can undo these actions.

If you see an exclamation mark, check the channel count before the insert and the number of sidechain inputs. For example, if the instrument previously supplied 16 channels and now supplies two, restore the original width first. The editor keeps the incompatible snapshot and blocks restoration until the counts match.

## Use separate detectors for a stereo pair

1. Insert the mono ACE Compressor on a stereo bus. In **Порты** (Ports), check that Ardour created two instances. Enable **Боковая цепь** (Sidechain), then click **+ Вход** (Add input) for a second detector.
2. Leave the main inputs on their respective channels. Connect the first blue input to the detector pin of the first instance and the second to the detector pin of the second instance. Enable **Sidechain** in the compressor itself.
3. Feed the voice to the first input, for example directly from the first output of the Voice bus. While the voice is speaking, only the left channel should compress. Swap the detector connections to move compression to the right.
4. Connect a different source to the second input. Save and reopen the project to check the setup. Disconnect the sources from an extra input before removing it. **− Вход** (Remove input) removes the last free port.

## Save the order of inputs or outputs

1. Press **Alt+Shift+A**. For inputs, select **Устройства** (Devices) or **Приложения** (Applications) on the left and **Дорожки** (Tracks) on the right. For outputs, reverse the direction. The same procedure works in the MIDI matrix.
2. Use the arrow keys to select a cell for the first channel of the desired strip. Press **G**. Alternatively, choose **Группы…** (Groups) from the strip’s quick menu.
3. Enter a name and select ports in order. For example, for eight inputs, select all eight and use **↑** to move the second above the first. Check the strip channel numbers on the right. The cross next to a port removes it from the list.
4. Press **Enter** to save. The group stays in your local profile and appears in other projects. Hold **Shift** when saving to replace a group with the same name. Saving or selecting a group leaves connections unchanged.
5. Click **Подключить группу** (Connect group). Existing connections stay in place. **Отключить группу** (Disconnect group) removes only the listed connections. If the strip lacks space or a port is unavailable, check the starting channel and press **F5** to refresh.

Inputs and outputs have separate group lists. You can use the same name in both. Deleting a group removes only its entry in your profile.

## Switch all inputs on one track

For two to eight inputs, open the input quick menu and select consecutive channels on one device. **Заменить на** (Replace with) changes the external inputs already assigned. Click a checked group to disconnect it. To keep several sources on one input, use the matrix or a named group.

If another client changes a connection while you are choosing, Radour refreshes the list and keeps the current routing. Reopen the menu and check the channels. The quick menu preserves connections from other strips and inputs that mix several sources.

## Record the return from an external application

Create a stereo bus named Return that feeds the master and a stereo track named Print with no connection to the master. In the matrix, select **Дорожки → Приложения** (Tracks → Applications) and route the source signal to the external application’s input. To hear only the processed audio, disconnect the source’s direct route to the master.

Select **Приложения → Шины** (Applications → Buses) and route the application’s left and right outputs to Return. Then select **Приложения → Дорожки** (Applications → Tracks) and connect the same pair to Print. Arm Print and press **Shift+Space** to start recording. Press **Space** to stop. To hear the take on its own, disconnect the live return and route Print to the master. Do not route Print back to the external application’s input.

## Switch Strict I/O on or off

Stop the transport. In the insert’s **Порты** (Ports) window, click **Гибкий ввод/вывод** (Flexible I/O). The label changes to **Строгий ввод/вывод** (Strict I/O). The switch affects the entire signal chain on the strip.

Try ACE Reverb on a mono track. In flexible mode, both effect inputs get the mono signal and two channels continue down the strip. Strict mode leaves the effect with one input and one output. The strip still feeds the stereo master. On a stereo track, Ardour creates two instances of the mono ACE Compressor.

Switching requires a standard mono or stereo strip with a stereo output, a stereo master and automatically configured effects. Save a manual mapping to a slot before changing it. Do not switch modes on strips with instruments or sidechains.

## Change the number of outputs

Right-click the output of an audio strip. With the transport stopped and flexible mode enabled, use **+** or **−** next to the output count. A new output starts unconnected. Reducing the width affects only the last channel. If Ardour needs that channel for processing or it still has a destination, the width stays the same.

## Pan two sends to opposite sides

1. Create two stereo buses. On a single mono track, add a pre-fader send to the first bus and a post-fader send to the second. Both sends start silent. Raise both levels.
2. Stop the transport. In each send’s menu, clear **Следовать панораме полосы** (Follow strip pan). A separate pan knob appears next to the level. Detector sends do not need this setting.
3. Drag the first knob left and the second right. Hold **Shift** for fine adjustment. Double-click to center the pan. The menu also offers preset positions.
4. Start playback and lower the main track fader. The first bus should hold its level while the second gets quieter. The source strip’s pan stays unchanged.

## Send a separate mix to an external application

1. Start an application with two available JACK audio inputs. In the mixer, stop the transport. On a mono or stereo strip, choose **＋ Плагин → Посыл… → Внешний JACK** (Add plugin → Send → External JACK) before or after the fader.
2. The new send starts silent. Right-click it and refresh the list with **↻**. Select the JACK entry with the receiver’s left and right inputs. Before raising the level, make sure the receiver does not feed the signal back to the source strip.
3. Raise the send level. To send audio only to the left or right, clear **Следовать панораме полосы** (Follow strip pan) and turn the send’s pan knob. You can keep two independent sends to internal buses on the same track.
4. When you reopen the project, explicitly select the saved pair marked with a circle. To remove the send, first click each connected pair again. As long as a connection is active, you cannot remove the send or undo its creation.

## Insert an external processor between effects

1. Stop the transport and disarm the tracks. On a mono or stereo strip, choose **＋ Плагин → Посыл… → Вставка JACK** (Add plugin → Send → JACK insert) before or after the fader. The insert starts disabled. Drag it into place before the desired effect. Both must have the same channel count.
2. Right-click the insert. Click **↻ JACK**. Connect **Посыл** (Send) to the processor input. Reopen the menu and connect **Возврат** (Return) to its output. The ↑ arrow shows the send channel count and ↓ shows the return count. Calibration requires exactly one connection per channel.
3. Leave the insert disabled. Turn off monitoring of the test signal. The external device or application must pass the signal from its first input to its first output without inverting polarity. Click **Измерить** (Measure). The insert sends a test signal through its first output. Reopen the menu and check the latency in samples. If the return is silent or unstable, the previous value stays in place.
4. Click **Включить вставку** (Enable insert) and start the transport. The return signal replaces the strip’s audio at the insert. Disable the insert to listen without the external processor. For faster-than-real-time export, first record the processed signal onto a separate track and disable the external insert.
5. If the client disappears, refresh the list. If you see **! Возврат** (Return warning), disable the insert and check both sides. Reconnect both sides manually after reopening the project. Repeat the measurement after changing the device, routing or block size. Before removing the insert, disable it and disconnect both sides.

## Record MIDI after external processing

1. In Studio, keep the original part on Keys and add a track named Piano with an instrument. Start an external application with separate JACK MIDI input and output ports. For this test, set it to transpose up five semitones and send on channel 6.
2. Press **Alt+Shift+M**, then **F5**. Under **Дорожки → Приложения** (Tracks → Applications), connect Keys to the application’s input. Reverse the direction and connect its output to Piano. Use the arrow keys and **Enter** or click the corresponding cells.
3. Check that Keys has no direct connection to Piano and the application has no return to Keys. Place the playhead before the original part. Arm Piano. Press **Shift+Space** to record and **Space** to stop.
4. Disarm the track and disconnect both routes in the same matrix. Listen to Piano on its own. In the recorded clip, check note pitches and durations, the channel and the controller messages. For example, if you converted CC1 to CC74, the new event should still line up with the same note.

## Replace the middle of a MIDI part

1. Stop the transport. In Studio, arm **Keys** and turn off looping. In the recording mode menu, choose **Замена · одна MIDI-дорожка без петли** (Replace · one MIDI track, no loop). The session stores this mode.
2. Set the punch-in and punch-out points, enable both and place the playhead before punch-in. Press **Shift+Space**, play the new part between the punch points and press **Space** to stop.
3. Check the two remaining sections of the old part and the new clip between them. An event exactly at punch-in is replaced. An event at punch-out stays in the right-hand section. Other repeats of the same source remain intact. **Отменить** (Undo) restores the original clips. **Повторить** (Redo) puts the take back.
4. To discard a recording as you play, press **Ctrl+Space**. An empty pass also leaves the old part intact. If the punch range contains a locked clip, move the punch points or unlock the clip before recording.

To hear two passes together, choose **Звук на звук** (Sound on Sound), enable looping and press **Alt+Shift+R**. Switch back to **С наслоением** (Layered) before recording audio or multiple tracks.

## Filter channels before recording or before the instrument

Stop the transport, disarm the track and release the keys. In the mixer, right-click the instrument and choose **Каналы** (Channels). On a track without an instrument, open the MIDI input or output quick menu.

1. On the **Вход до записи** (Input before recording) tab, click **Все** (All), then **6**. If an application sends notes and controllers on channels 6 and 9 at the same time, only channel 6 events will be recorded. In **Пропускать** (Pass) mode, clicking a number adds or removes that channel. **Shift+click** a number to keep just that channel.
2. On the **Воспроизведение** (Playback) tab, select **Перевести на** (Remap to), then **16**. Clip events now reach the instrument and the MIDI thru output on channel 16. The clips retain their original channel numbers.
3. To hear clips on their original channels, click **Все** (All) on the playback tab. This leaves the input setting unchanged. Use **Ctrl+Z** to undo each change.

In **Пропускать** (Pass) mode, leaving all numbers unselected blocks notes and channel controllers. If you hear nothing, check both tabs and the MIDI connection in the instrument’s **Порты** (Ports) tab. Both channel settings stay with the track when you replace the synth.

### Start playback in the middle of a note

1. On the **Воспроизведение** (Playback) tab, enable **Подхват нот с середины** (Chase notes). If **Подхват выключен в движке** (Chase disabled in the engine) appears below the button, the track retains its setting, but Ardour’s global setting still blocks note chase.
2. Place the playhead in the middle of a long note and press **Space**. The engine sends a new Note On with the original velocity. To hear only subsequent attacks, disable chase and move the playhead again. Press **Ctrl+Z** to undo the change.
3. When you stop, Ardour releases the sustain pedal and notes. If a note sticks, keep the instrument connected and press **!** to the left of the metronome. This resets the pedal, notes and controllers on all 16 channels of the MIDI tracks. Playback continues and subsequent notes will sound.

Chase applies to notes. To start with a specific pedal or pitch bend setting, place those events at the start point. If you start later, the receiver may retain its previous values.

### Change bank and program at a marker

1. Stop playback. In **Позиции** (Locations, **Alt+L**), add a standard marker at the desired position. Click **Сцена MIDI…** (MIDI scene) in its row.
2. Enter three numbers separated by spaces and press **Enter**. For example, `13 259 11` specifies channel 13, bank 259 and program 11. As in GTK, numbering starts at one. The MIDI port receives CC0 with value 2, CC32 with value 2 and Program Change 10. To change just the program, enter `13 0 11`. To remove the assignment and keep the marker, enter `13 0 0`.
3. Open **MIDI-соединения** (MIDI connections, **Alt+Shift+M**). Connect the source **Приложения → Сцены MIDI · Scene out** (Applications → MIDI scenes · Scene out) to the desired track input. Enable input monitoring on the track. To play clips at the same time, monitor both input and disk.
4. Create a second scene on the same channel. Start playback before the first marker. Jump past the second, then back between the markers. Check the program change in the MIDI log for the track input. You can undo the assignment and the connection separately.

When you relocate the playhead, Ardour uses the most recent scene on the timeline. Set both bank and program if you need both restored after a jump. During recording, the engine skips scene messages when passing markers.

### Check SysEx and channel messages

1. Open **Окна → Журнал MIDI-событий** (Windows → MIDI event log). In **Порт** (Port), choose the MIDI input of the desired track. Selecting another port starts a fresh list.
2. Set the event type to **SysEx**. Left-click to cycle forward and right-click to go back. System messages have no MIDI channel. To check notes alone, select **Ноты** (Notes), then choose the channel with the adjacent button. To see the full stream again, select **Все события** (All events) and **Все каналы** (All channels).
3. Check the length next to SysEx and the bytes below it. The number to the left of each row is the zero-based index of its first byte. In hexadecimal, a complete message starts with `f0` and ends with `f7`. The log shows up to 256 bytes per message and marks truncated messages. Scroll up to see the beginning of a long transmission.
4. The log pauses during recording. Stop recording, select the track’s MIDI output and play the take. Use a virtual receiver for this check. SysEx can change the settings of a connected instrument.

Log filters affect only the visible rows. Notes, controllers and SysEx still reach the track. **Очистить** (Clear) removes the log entries and keeps the take.

### Record two controllers onto one track

1. In the MIDI matrix, choose **Приложения** (Applications) as sources and **Дорожки** (Tracks) as destinations. Find the track’s MIDI input. Connect both application outputs in its column.
2. If the keyboard transmits on channel 2 and the pads on channel 3, keep only **2** and **3** on the **Вход до записи** (Input before recording) tab. Other channels will be excluded from the take. If two sources share a channel, you can no longer tell them apart by port after recording.
3. Record a take, stop the transport and disarm the track. In the editor, open **События** (Events) and compare CC74, pitch bend and pressure on each channel. Keep **Все** (All) on the **Воспроизведение** (Playback) tab so each part retains its own messages.
4. If the receiver listens only on channel 16, select **Перевести на → 16** (Remap to → 16). Both parts will send pitch bend and channel pressure on the same channel. Each can now affect the other’s pitch and pressure. Restore **Все** (All) to play them independently.

In engine version 0.2, pitch bend on channels 2–16 could reach the output even with an empty playback filter. The fix applies when reading the clip. You can keep the original take.

## Build a part from patterns

1. Create an empty MIDI region or find an unused section of an existing one. In **F8**, click **Паттерн** (Pattern). The session stores banks **A**–**H**. A dot next to a letter means the bank already contains rows.
2. Click **+ Ряд** (Add row). Click a step to toggle it. **Shift+click** to change the accent or right-click to select a cell without changing it. The controls below the grid set the note, channel, cycle length and step duration for the row. Velocity, length as a percentage and accent boost apply to the selected cell. The final velocity is capped at 127.
3. To test the timing, leave one note on the first step of each of two rows in **A**. Set both rows to **1/64** steps. Set the first cycle to **16** steps and the second to **15**. The shorter row skips the gray cells on the right and remembers their settings. The rows will start together again after 240 steps, or 28,800 ticks. Choose a section of 30,720 ticks to hear them line up.
4. For a single section, click **Вставить паттерн** (Insert pattern). To build a chain, first select **B**, 1920 ticks, one repeat and **+ Раздел** (Add section). Add **A** for 30,720 ticks and **C** for 1920 ticks with two repeats. All three banks need active steps. Check the start and total length, click **Вставить цепочку** (Insert chain) and press **Esc** to return to the notes.
5. Change the velocity of a note in the second repeat of **C** only. The first repeat and the bank stay unchanged. Each insertion creates ordinary MIDI notes. If the region itself has linked copies, they still share the same source.

The editor keeps the section list only while the window is open. Saving the project preserves the banks and inserted notes. Every section and repeat starts its cycles on the first step. Radour cancels the entire insertion if a boundary would cut a note short, if notes of the same pitch and channel would overlap or if the result would exceed 1024 notes.

## Switch to drum view and audition keys

1. In **F8**, select a MIDI region and click **Ударные** (Drums). All regions on this track now show short onset marks in place of long rectangles. Click again to see the original durations. The track stores the setting and you can undo it.
2. In the regular piano layout, click **По нотам** (Fit to notes). The editor fits the view to the lowest and highest pitches used on visible channels. Click again to return to the previous zoom level.
3. Stop the transport and disarm the track. Click a key label to the left of the grid. The track sends a short note on the current channel at the current velocity, subject to the playback filter. Channel remapping also applies to the note release. With no channels enabled in the filter, no note is sent. Auditioning leaves the region and undo history unchanged.

## Create a linked repeat or an independent copy

In the track view, select a MIDI region with no time range selected. Make sure there is room after it for the repeat. **Ctrl+Shift+D** creates a linked repeat. **Ctrl+D** creates an independent copy. In the first case, editing a note in **F8** changes every region that shares the source. In the second, it changes only the copy.

An independent copy also includes trimmed material. Open it in **F8 → Источник** (Source), restore the boundaries and compare it with the original. Note positions within the source, controller points and release velocities are preserved.

## Reveal hidden notes and adjust MIDI region boundaries

1. Stop the transport, disarm the track and select the repeat in **F8**. Open **Источник** (Source). No material precedes source position zero. Gray portions of notes on either side of the active section show what is still available. You can also see CC, pitch bend, pressure, program changes and SysEx separately.
2. Select **Начало** (Start) and click in the grid. Right-click to set the end. For example, to include beats two and three of a 4/4 bar, set **1920–5760**. The region includes a note starting at tick 1920 and excludes an attack at tick 5760.
3. **Tab** switches between edges. **←** and **→** move the selected edge by one step, or by one tick with **Shift**. Use **Page Up** and **Page Down** to turn pages, and **Home** and **End** to go to the first and last pages. **Сетка** (Grid) changes the step size. **Сбросить** (Reset) restores the draft’s original boundaries.
4. Press **Enter** or click **Применить** (Apply). Both edges change in one undoable step. Adjacent repeats and MIDI events stay intact. If another client changed the session in the meantime, click **Обновить** (Refresh) and check the boundaries.
5. To reveal hidden material again, choose **Источник → Раскрыть → Применить** (Source → Expand → Apply). Expansion stops at the source length and the session boundaries. To edit the notes themselves, return to the regular editor. Note edits affect linked repeats.

## Choose a scale and check a Scala tuning

1. Stop the transport. In **Alt+O → Гамма и строй** (Scale and tuning), use **←** and **→** to choose the tonic and **↑** and **↓** to choose the mode. Press **Enter**. In **F8 → Строй** (Tuning), you can see frequencies for all 128 keys. Page through the table with **←** and **→**. Green marks the tonic. In a wide window, the right side shows the deviation in cents from equal temperament with A4 = 440 Hz.
2. Click **+ Файл…** (Add file) and add an SCL file. Add a KBM file the same way if it defines your keyboard mapping. Choose a scale on the left and a mapping on the right, or **Без карты** (No mapping). Until you click **Применить** (Apply), the table shows the active tuning. Click **Обновить** (Refresh) to reread files from `Import`.
3. Check the reference key and the adjacent octave. Without a KBM file, the scale starts at C4 and the reference is A4 = 440 Hz. With a mapping active, × marks an unmapped key. Press **Esc**. Scale degrees and gaps appear on the left of the piano roll. The table provides a reference and highlights the keys. Synth sound and outgoing MIDI events stay unchanged, even for notes marked ×.
4. Press **Ctrl+S**. The project saves the numeric data and can reopen without the original SCL and KBM files. To see the previously selected key again, choose **Строй → Вернуть гамму проекта** (Tuning → Restore project scale). You can undo and redo these changes.

If the table changes while you are choosing files, click **Сбросить выбор** (Reset selection), check the active table and select the files again. The original files and the tuning already in use stay intact.

## Enter MIDI one step at a time

1. Stop the transport. In Studio, press **Alt+K** and connect the on-screen keyboard to **Keys**. Press **Alt+Shift+M** and connect a second keyboard or an application output to the same input. Check which input channels are enabled. Close the MIDI log if it is open.
2. In **F8**, select the region, check how many linked repeats it has and click **По шагам** (Step entry). Click the ruler above the notes to place the gold cursor. The numbers on the right show its position in ticks from the start of the clip and the step length.
3. Choose **1/4** and press a key. The cursor advances by 1920 ticks regardless of how long you hold the key. For a dotted eighth note, choose **1/8** and **С точкой** (Dotted). **Пауза** (Rest) skips one step. In **Триоль** (Triplet) mode, three sixteenth notes occupy 960 ticks.
4. Enable **Аккорд** (Chord), hold down several keys and release them. When you release the last key, the whole chord takes up one step. **Продлить** (Extend) adds the selected step length to the last note or chord. **К такту** (Next bar) moves the cursor to the next bar line when meter and tempo are constant.
5. Click **По шагам** (Step entry) again and listen to the result. Notes are saved in the region’s shared model. Make an independent copy before entering notes if you want to change only one repeat.

Step entry uses the pitch, velocity and channel after the track filter. It ignores controllers and pressure. Use regular MIDI recording to capture articulation. If a note would overlap another of the same pitch on the same channel, the step cursor stays in place.

## Move a note with its MPE events

In **F8**, click **▾** next to the channel number above the keys on the left. Each cell shows the channel number and the number of notes in the region. Use **Цвет по каналу** (Color by channel) to distinguish parts. **Только этот канал** (This channel only) hides other notes and their velocity bars. In this mode, **Ctrl+A** selects notes on visible channels only. Sound and track filters stay unchanged.

1. Under **Переносить с нотой события MPE** (Move MPE events with the note), choose **Нижняя** (Lower) for voices on channels 2–16 or **Верхняя** (Upper) for channels 1–15. The zone’s master channel is reserved for control messages. Set the synth to the same zone. The editor sends no zone configuration commands.
2. Select a note on channel 2. To move it to another channel, turn off **Только этот канал** (This channel only), open **▾**, select the unused channel 4 and click **Перенести на 4** (Move to channel 4). If you choose **Выкл.** (Off), only the note changes.
3. Drag the note in time or change its length. Pitch bend, channel pressure, CC74 and polyphonic pressure for that key move with it. Stretching preserves the relative positions of the points to the nearest tick. Press **Q** to quantize the note and its points together. **Ctrl+D** copies them. **Delete** removes the note and its points. Press **Ctrl+Z** once to undo each operation.
4. If two notes sound at once on the same channel, the editor cannot tell which note owns the pitch bend. Separate the voices by channel or turn off **Переносить с нотой события MPE** (Move MPE events with the note). If the destination already contains unrelated events or shortening a note would squeeze two points onto one tick, the entire operation is canceled.

Events from note onset up to, but excluding, note release move with the note. A pitch bend reset exactly at release, pedal events, other controllers and program changes stay in place. Edits to a shared MIDI source are audible in all its repeats. When you select another region, enable the option again.

## Build a chord and align its attacks

1. Stop the transport. In **F8**, select one note and open **Инспектор → Аккорды** (Inspector → Chords). Starting from note 60, **maj** creates notes 60, 64 and 67. Choosing **maj6/9** on the same selection gives you 60, 64, 67, 69 and 74.
2. **Вверх** (Up) moves the lowest voice above the others. **Вниз** (Down) brings it back. **Drop 2** lowers the second voice from the top by an octave. In the example above, that moves 69 → 57. Press **Ctrl+Z** to undo. If a note collides with another on the same channel, check for free space before trying again.
3. In **Квантизация** (Quantize), enable **Начало** (Start), disable **Конец** (End) and choose a grid. Leave **Порог** (Threshold) at zero, set **Сила** (Strength) to 50% and press **Q**. Undo, select 100% and compare with full snapping. Hold **Shift** while scrolling to adjust strength by one percentage point.
4. For a precise check, move one note’s start from zero to tick 110. With a grid of 480 ticks, zero threshold and swing off, quantizing at 50% leaves the note at tick 55. The grid aligns to the session, so this example assumes the region starts at the beginning of the project.

## Edit a note and adjust the dynamics of a group

In **F8**, open a melodic part, stop the transport and select a note. Click **Ноты ▴** (Notes) at the bottom left. Click a row to select a note. **Shift+click** to add notes to the selection or remove them. **Все C4 на кан. 1** (All C4 notes on channel 1) selects every note of that pitch on that channel in the region. The label follows the current note.

- On the **Нота** (Note) tab, click a column and type the tick position, MIDI note number, duration, attack velocity or channel. The up and down arrows change the value by one. **Tab** moves to the next field. Release velocity is read-only. **Enter** applies the edit to the current note. **Esc** closes the list without saving.
- For a crescendo, select several notes. Hold **Alt** and drag across the **Velocity** lane from the first attack to the last. Higher means louder and lower means softer. The numbers next to the bars show note velocities. The line affects selected attacks within its span. A single **Ctrl+Z** undoes the entire drag.
- For precise values, choose **Ноты ▴ → Динамика** (Notes → Dynamics) and set the starting and ending velocities. With 126 and 39, four evenly spaced notes get 126, 97, 68 and 39. Simultaneous attacks get the same value. If all attacks are simultaneous, they get the starting value.
- Use **Условие** (Condition) to raise only quiet notes. Enter 75, choose **<**, then enter 95 and click **Применить** (Apply). Only selected notes with a velocity below 75 change.
- Under **Перебор** (Strum), enter 24 ticks and choose **Снизу вверх** (Low to high). In each selected chord with a common onset, each successive note starts 24 ticks after the previous one. Durations stay unchanged. If a note would extend beyond the region or overlap a note of the same pitch and channel, the edit is rejected.

## Compare two MIDI event lanes

In Studio, press **F8** and select the Keys part. Stop the transport. At the bottom, click **События** (Events) above the **Velocity** label. Both lanes share the channel selection. The window displays channels from 1 to 16. Octet drums use channel 10.

1. Choose **Бендер** (Pitch bend). Click the channel field and enter 2. Set the tick to 960 and the value to 10001. Press **Enter** or click **Записать** (Write). The center value for pitch bend is 8192.
2. Click **+ Полоса** (Add lane). For the second lane, open **События** (Events), choose **Контроллер** (Controller), enter number 74 and click **Показать** (Show). You can now see pitch bend and CC74 together. **Показать** (Show) changes only the view.
3. Click in a lane to place a point on the grid. Hold **Alt** to place it between grid lines. **Shift+click** to edit it precisely or right-click to delete it. In the editor, type a value with the number keys or use the up and down arrows to change it by one.
4. For pressure on a single key, choose **По нотам** (Polyphonic pressure) and the MIDI note number. For channel pressure, choose **Давление** (Pressure). Click **− Полоса** (Remove lane) on a lane you no longer need to hide it without deleting events.

Tick positions are relative to the start of the clip. A quarter note lasts 1920 ticks. Changes to a source appear in all its linked repeats.

## Switch between linear and stepped playback

1. In the Studio example, stop the transport and open **Keys** in **F8**. In the header on the left of the lower lane, click **Velocity** to switch to **CC 1** on channel 1.
2. Between **CC 1** and **+ Полоса** (Add lane), the current setting reads **Линия** (Linear). Click it. In **Ступени** (Stepped) mode, only recorded points reach the output. Each value holds until the next event. Press **Ctrl+Z** to restore linear playback.
3. Open **События** (Events) for a second controller, pitch bend or pressure. Choose the channel and, for polyphonic pressure, the pitch. If a lane contains points, you can change its playback mode independently. Linked repeats of one MIDI source share that setting.

During linear playback, Ardour generates intermediate events at the output. For pitch bend and pressure, the initial value may appear before the first point you set. To preserve the original performance timing, keep **Ступени** (Stepped). For the CC64 pedal, check that pressing and releasing it remain two separate events.

## Transfer MIDI between sessions

1. Press **Ctrl+I**. Select a `.mid` file and check its type (0 or 1), channels, track count and PPQN (ticks per quarter note). For a file with tempo and meter markers, the bottom of the window shows the initial values and the number of changes. Import keeps the tempo and meter of the **current session** and converts note positions to its musical ticks.
2. If you plan to pass the MIDI on, choose **Новые дорожки → Без инструмента** (New tracks → No instrument). Click **Разделить по каналам** (Split by channel) if needed. For a strip with a synth and only an audio output, use regular audio export to export the sound.
3. Stop the transport. In the session menu, choose **Экспортировать MIDI…** (Export MIDI). On the **Каналы** (Channels) tab, select up to 32 MIDI outputs. On the **Отрезок времени** (Time span) tab, select a range.
4. On the **Формат** (Format) tab, choose **SMF 1** and **1920 PPQN** to preserve the session’s full tick resolution. The first track in the file contains tempo and meter. Each selected output gets its own track after that. If you export from the middle of a song, the file starts with the tempo and meter at the cut.
5. If the receiving application requires a single track, choose **SMF 0**. Channel numbers are preserved. Events on the same channel from different strips end up together, so assign the parts to separate channels first.

**По выходам** (One file per output) creates separate files without a tempo map. Use this mode for tempo ramps or bars, beats and ticks (BBT) reset markers. All three modes export events at the outputs after processing, including intermediate controller values.

## Test the sustain pedal in an empty session

Create a MIDI track with **ACE Reasonable Synth** and route it to the master. Create a clip on the track. In **F8**, enter two short notes of the same pitch with different velocities on one channel, followed by several simultaneous notes.

In **События → Контроллер** (Events → Controller), enter controller number **64** on the same channel. Write a value of **127** before the simultaneous attacks and **0** after the keys are released. The notes should sustain until the pedal is released. For comparison, undo the pedal press, listen to the shorter ending and redo the edit. To check the exported sound, select the master.

## Play different sounds from one SoundFont

1. Stop the transport and release the keys. In the Studio example, press **F4**. On the **Keys** strip, right-click **ACE Reasonable Synth**. Click **SF2…** and choose a standard SoundFont 2 file up to 512 MiB. ACE Fluid Synth replaces the instrument and keeps the stereo pair connected.
2. If the bank is already in the working copy’s `Import` folder, choose **SF2 · имя файла** (SF2 · file name) from the same menu. Changing banks creates a new insert with default settings. **Ctrl+Z** restores the previous insert and its settings. **Ctrl+Shift+Z** repeats the replacement.
3. Open the **Keys** clip in **F8**. In **События → Программа** (Events → Program), enter bank and program numbers available in the selected SF2 before the first note. Set different programs for channels 1 and 2. Assign the notes in each part to the corresponding channel. In **Каналы** (Channels), keep playback enabled for all channels.
4. ACE Fluid Synth has one stereo output for all 16 MIDI channels. To process left and right separately, create two mono buses. In the **Alt+Shift+A** matrix, route output 1 to the first bus and output 2 to the second. Disconnect the direct routes to the master and pan the buses left and right.

Save the project and move the entire session folder, including `plugins`. The instrument reads its own copy of the bank. If the strip shows **! Нет SF2** (Missing SF2), choose an available bank from the insert menu or restore **ACE Reasonable Synth**. Saving and export remain unavailable until you make the replacement. For a second independent instrument, create another MIDI track and assign its bank separately.

## Change bank and program

In **События** (Events), choose **Программа** (Program). On channel 2 at tick 720, set **Банк MSB** (Bank MSB) to 5, **Банк LSB** (Bank LSB) to 6 and **Программа** (Program) to 7. All three values range from 0 to 127. **Записать** (Write) creates a single Ardour program change. During playback, the output sends CC0, CC32 and Program Change in that order. **Удалить** (Delete) removes the event only on the selected channel. **Ctrl+Z** restores it along with the bank.

### Find a sound by name

1. Stop the transport. In the **F8** editor, open **События** (Events). Set channel 3 and tick 720. Click **MIDNAM…** and enter `SC-88 Pro` on the **Модель** (Model) tab. Press **Enter**.
2. On the **Звук** (Sound) tab, enter `Pop Celesta`. Check for bank 131 and PC 8 next to the name. Press **Enter**. The draft now shows MSB 1, LSB 3 and program 8. Click **Записать** (Write) to save the event. Until then, you can close the draft with **Esc**.
3. To search within one bank, select it on the **Банк** (Bank) tab. Click **Звук** (Sound) to search all banks again. **Delete** clears the search. Use the arrow keys and **Page Up** / **Page Down** to browse the results. **Esc** takes you from the list back to the event fields.
4. For drums, set channel 10. Select **Модель → MMA · Generic** (Model → MMA · Generic) and **General MIDI** mode. The **Ноты** (Notes) tab shows key names. For example, **Snare Drum 1** selects key 38 for polyphonic pressure. On the **CC** tab, search for `Brightness` to select CC74.

MIDNAM gets names from installed device descriptions. The model selection applies to the editor window. The clip stores numeric events and the MIDI channel. To send them to an external synth, connect the track’s MIDI output to it separately.

## Choose an output when creating a strip

Stop the transport. Double-click empty space in the mixer or press **Ctrl+Shift+N**. For an audio track or bus, set **Выход** (Output) to **Мастер L+R** (Master L+R) or **Не подключать** (Leave disconnected).

For mono or stereo, click **Выбрать пару JACK →** (Choose JACK pair) until the desired pair appears. Check both channels before adding the strip. The strip feeds the device directly, bypassing the master. If you selected several tracks, all will play through that pair. An extra output added later with **+** in the matrix starts unconnected.

To undo strip creation, first disconnect the strip from external ports. After reopening the project, check the labels and reconnect the desired pair manually.

## Route a multichannel bus in channel order

On a bus with three or more outputs, check the panner even if the pin map looks right. Ardour’s spatial panner can send one signal to several speakers.

To send the channels straight through, stop the transport. Right-click the strip output and choose **1:1**. The number of channels after processing must match the output count. Strip effects stay enabled. The button toggles only the panner bypass. Click it again or press **Ctrl+Z** to restore the previous distribution.

## Record audio after input EQ

1. Stop the transport. In the mixer, open the connection list for the desired mono input. Disconnect the direct route and click **＋ EQ** next to the input tabs. Reopen the list and choose **ACE EQ до записи · −6 дБ** (ACE EQ before recording · −6 dB).
2. Press **Alt+Shift+A**, then **F5**. Connect the device or application to this track. The quick list marks the path **Через EQ** (Through EQ). At the bottom of the matrix, ACE EQ and its gain appear between the source and destination. Enable input monitoring.
3. For comparison, insert a regular ACE EQ on the track. Open the first output’s list and click **＋ EQ** next to the output tabs. Choose a dedicated JACK meter input for that output. Direct connections to other destinations stay in place.
4. Set the overall gain at each of the three stages to −6 dB and leave all frequency bands flat. For a mono signal, pan hard left and leave the fader at 0 dB. Record a take. The level in the file should drop by 6 dB. The meter on the first output should show a drop of 18 dB.

Before removing the effect, disconnect its external port. After reopening the project, restore the external connection manually. Until then, the input effect is unavailable for recording.

## Check the sum of two buses

1. Create three stereo tracks named A, B and C and two stereo buses with automatic connections disabled. Turn down the monitoring volume. Press **Alt+Shift+A**, then **F5**. Feed the same quiet stereo pair to all three tracks and enable input monitoring.
2. Choose **Дорожки → Шины** (Tracks → Buses). Connect A to both buses, B to the first and C to the second. Hold **Ctrl** to connect a pair. Under **Шины → Устройства** (Buses → Devices), assign both buses to the same output pair. Check that the tracks have no other destinations.
3. With equal levels and a synchronized signal, you hear four identical signal paths summed together. During playback, disconnect the pair from A to the first bus. The amplitude at the shared output should drop by one quarter. Press **Ctrl+Z** to restore the fourth path.

## Check the processing load of a multichannel insert

In the plugin load window, one row shows the processing time of the entire insert, including all its instances. Compare the peak time with the block duration while playing the same passage. Stop the transport before changing the instance count.

A single mapping supports up to 64 instances and a combined total of 512 input and output pins, including MIDI. Whichever limit you reach first prevents further increases. Actual load depends on the effect, sample rate and block size. If a mapping is incompatible, the previous connections and undo history stay intact.
