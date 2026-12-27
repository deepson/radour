//! Small, synchronous control surface for a single local DAW instance.
//! Its callback must hand requests to the UI thread, never the audio callback.
pub mod cue_map;
pub mod engine;
pub mod live_mic;
pub mod local_collab;
pub mod project_transport;
pub mod remote_input;
mod script;
mod stdio;
pub mod worker;

pub use script::{run_lua, run_lua_with};
pub use stdio::{serve, serve_with};

/// The file editor exposes only the commands it actually implements.
#[derive(Clone, Copy)]
pub enum Surface {
    Project,
    Ardour,
    Live,
}

impl Surface {
    fn catalog(self) -> Vec<Tool> {
        let mut list = tools();
        if let Surface::Live = self {
            list.retain(|t| {
                matches!(
                    t.name,
                    "session.status"
                        | "session.regions"
                        | "transport.play"
                        | "transport.seek"
                        | "edit.undo"
                        | "edit.redo"
                )
            });
            for tool in &mut list {
                match tool.name {
                    "edit.undo" => {
                        tool.description =
                            "Undo the last music, mixer or Auto Play change in this live window."
                    }
                    "edit.redo" => {
                        tool.description =
                            "Redo the last music, mixer or Auto Play change in this live window."
                    }
                    "session.regions" => {
                        tool.description = "Return native audio regions on active track playlists."
                    }
                    _ => (),
                }
            }
            let int = |minimum: i64, maximum: i64| json!({"type":"integer","minimum":minimum,"maximum":maximum});
            let id = json!({"type":"string","minLength":1,"maxLength":64});
            let frame = int(0, 1 << 48);
            let meter = json!({"type":"string","enum":["peak","peak0","rms","din","nordic","bbc","ebu","k20","k14","k12","vu"]});
            let lanes =
                json!({"type":"array","minItems":1,"maxItems":256,"uniqueItems":true,"items":id});
            let spans = json!({"type":"array","minItems":1,"maxItems":128,
                "items":{"type":"array","minItems":2,"maxItems":2,"items":frame}});
            let silence = json!({"tracks":lanes,"regions":lanes,"threshold":{"type":"number","minimum":-120,"maximum":0},"minimum":int(1,2147483647),"fade":int(0,2147483647)});
            let amp = json!({"type":"number","minimum":0,"maximum":16});
            let times = json!({"type":"array","minItems":2,"maxItems":1024,"items":frame});
            let levels = |upper: f64| json!({"type":"array","minItems":2,"maxItems":1024,"items":{"type":"number","minimum":0,"maximum":upper}});
            let curve_edit =
                json!({"type":"string","enum":["copy","cut","delete","paste","offset"]});
            let note =
                json!({"clip":id,"channel":int(0,15),"tick":int(0,1000000000),"key":int(0,127)});
            let chord = |min: u64| {
                json!({"type":"array","minItems":min,"maxItems":1024,"uniqueItems":true,
                "items":{"type":"array","minItems":6,"maxItems":6,"items":int(0,1000000000)}})
            };
            let pattern = json!({"type":"array","maxItems":8,
                "items":{"type":"array","minItems":52,"maxItems":52,"items":int(0,1920)}});
            let zone = json!({"type":"string","enum":["lower","upper"]});
            let quantize = json!({"clip":id,"before":chord(1),"start":{"type":"boolean"},"end":{"type":"boolean"},"start_grid":int(1,1920),"end_grid":int(1,1920),"threshold":int(-1920,1920),"strength":int(0,100),"swing":int(-250,250)});
            let mut mpe_quantize = quantize.clone();
            mpe_quantize["zone"] = zone.clone();
            let mut add = note.clone();
            add["length"] = int(1, 1000000000);
            add["velocity"] = int(1, 127);
            let mut change = add.clone();
            change["to"] = int(0, 1000000000);
            change["pitch"] = int(0, 127);
            for (name, description, fields) in [
                (
                    "music.snapshot",
                    "Read tempo, meter, bus gains, launch rows and linked MIDI clips. Each note is [clip tick, key, duration, velocity, channel, release] at ppqn ticks per quarter.",
                    json!({}),
                ),
                (
                    "music.source",
                    "Inspect the full MIDI source while stopped. Ticks start at the source origin. Bounds and allowed are half-open [first,last). Notes match music.snapshot, events are [tick,kind,number,value,channel], bank/program for program, byte count only for sysex. Inspecting does not reveal events to playback.",
                    json!({"clip":id}),
                ),
                (
                    "music.note_mode",
                    "Set the native note mode of the entire MIDI track while stopped. Supply a clip on that track and before=clip.note_mode. Switching between sustained and percussive does not rewrite MIDI notes or incoming data.",
                    json!({"clip":id,"before":{"type":"string","enum":["sustained","percussive"]},"after":{"type":"string","enum":["sustained","percussive"]}}),
                ),
                (
                    "music.crop",
                    "Trim or reveal a MIDI source range at both ends as one undoable edit while stopped. Use clip, source, start and exact bounds as before from music.source. After is [first,last) in source ticks within allowed. Does not move, change, or delete source events.",
                    json!({"clip":id,"source":id,"start":int(0,1000000000),"before":times,"after":times}),
                ),
                (
                    "music.midnam",
                    "List installed MIDI device names on stopped transport. Use empty model and mode, bank=-1 and program=-1 for models. Select a model, channel 0..15 and mode (empty for first). Read banks, programs, controls and notes as [number,name], patches across banks as [bank,program,name,group]. Bank=MSB*128+LSB. Use -1 for first bank/program. This never sends MIDI.",
                    json!({"model":{"type":"string","minLength":0,"maxLength":256},"mode":{"type":"string","minLength":0,"maxLength":256},
                           "channel":int(0,15),"bank":int(-1,16383),"program":int(-1,127)}),
                ),
                (
                    "location.midi_scene",
                    "Set an Ardour position marker's Scene out change on stopped transport. MIDI channel 0..15, bank (MSB*128+LSB) 0..16383 and program 0..127. -1 omits a message. Set both to -1 to remove the scene and keep the marker.",
                    json!({"id":id,"channel":int(0,15),"bank":int(-1,16383),"program":int(-1,127)}),
                ),
                (
                    "location.add",
                    "Add an Ardour position (equal start/end) or range in session samples. Get IDs from music.snapshot.",
                    json!({"start":frame,"end":frame,"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "arrangement.edit",
                    "Copy, move or delete the entire section from id to the next boundary across ALL playlists, including inactive ones. at is the final insertion sample (zero for delete). Stop first. Undo with edit.undo.",
                    json!({"id":id,"mode":{"type":"string","enum":["copy","move","delete"]},"at":frame}),
                ),
                (
                    "location.section",
                    "Place an arrangement boundary at start (samples). Two consecutive boundaries define one selectable section.",
                    json!({"start":frame,"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "location.cd",
                    "Place a CD track marker at start (samples).",
                    json!({"start":frame,"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "location.cue",
                    "Place a native launcher cue at start (samples). Use cue 0..15 for A..P or -1 to stop all.",
                    json!({"start":frame,"name":{"type":"string","minLength":1,"maxLength":128},"cue":{"type":"integer","minimum":-1,"maximum":15}}),
                ),
                (
                    "location.cd_text",
                    "Set a native CD track field, or pass an empty value to clear it. ISRC up to 12 characters. For scms and preemph pass on or empty.",
                    json!({"id":id,"key":{"type":"string","enum":["isrc","performer","composer","scms","preemph"]},"value":{"type":"string","minLength":0,"maxLength":100}}),
                ),
                (
                    "location.flag",
                    "Set a lock, visibility, CD or arrangement section flag. CD and section are mutually exclusive. Hidden entries are in music.snapshot.hidden_locations. Other edits require a visible unlocked item.",
                    json!({"id":id,"flag":{"type":"string","enum":["hidden","locked","cd","section"]},"enabled":{"type":"boolean"}}),
                ),
                (
                    "location.rename",
                    "Rename an editable location by ID.",
                    json!({"id":id,"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "session.set_end",
                    "Move the session end to a sample position after the start without trimming regions. Undoable when stopped.",
                    json!({"frame":frame}),
                ),
                (
                    "session.fit_end",
                    "Set the session end to the last region across active playlists. Undoable when stopped.",
                    json!({}),
                ),
                (
                    "location.move",
                    "Set start and end in session samples without changing location kind.",
                    json!({"id":id,"start":frame,"end":frame}),
                ),
                (
                    "location.remove",
                    "Remove an editable location by ID.",
                    json!({"id":id}),
                ),
                (
                    "music.region",
                    "Create a new MIDI source and region in an empty [start,end) span on a MIDI track. Sample times round to the beat grid of the session clock.",
                    json!({"track":id,"start":frame,"end":frame}),
                ),
                (
                    "music.transfer",
                    "Move a MIDI region, make a linked copy or fork its MIDI source onto a MIDI track. at is the new start in session samples.",
                    json!({"clip":id,"track":id,"at":frame,"mode":{"type":"string","enum":["move","link","fork"]}}),
                ),
                (
                    "music.trim",
                    "Move one MIDI region boundary to session sample at, retaining original note and controller data.",
                    json!({"clip":id,"edge":{"type":"string","enum":["left","right"]},"at":frame}),
                ),
                (
                    "music.split",
                    "Split a MIDI region at a session sample with Ardour's native playlist operation.",
                    json!({"clip":id,"at":frame}),
                ),
                (
                    "music.delete",
                    "Remove a MIDI region from its playlist, preserving its source.",
                    json!({"clip":id}),
                ),
                (
                    "music.rename",
                    "Change the MIDI region label without renaming its track.",
                    json!({"clip":id,"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "music.flag",
                    "Set mute, opacity or position lock on this MIDI region only.",
                    json!({"clip":id,"flag":{"type":"string","enum":["muted","opaque","position_locked"]},"enabled":{"type":"boolean"}}),
                ),
                (
                    "music.quantize",
                    "Apply Ardour Quantize to exact music.snapshot rows in one clip. Both grid sizes and threshold are in ticks (1920 per quarter). Select start or end or both. Strength in percent, swing in native units. One undo.",
                    quantize,
                ),
                (
                    "music.mpe_quantize",
                    "Apply music.quantize to unambiguous MPE member voices. Also retime each note's pitch bend, channel pressure, matching poly pressure and CC74. Supply zone lower (master channel 0) or upper (master 15).",
                    mpe_quantize,
                ),
                (
                    "music.mpe",
                    "Edit MPE voices as one undoable operation. Like music.notes but include pitch bend, channel pressure, CC74 and matching poly pressure in [start,end). Preserve release, retime points in proportion to length. Lower zone excludes channel 0, upper excludes 15. Use empty before for insert, empty after for remove. No RPN sent. Reject ambiguous voices and existing destination events.",
                    json!({"clip":id,"zone":zone,"mode":{"type":"string","enum":["change","copy","remove","insert"]},"before":chord(0),"after":chord(0)}),
                ),
                (
                    "music.tuning",
                    "Display a Scala keyboard tuning from session Import. Use before=music.snapshot.tuning.id, scl and optional kbm filenames from music.snapshot.tunings. Pass empty kbm for a linear map (middle C4, A4=440), empty scl and kbm to restore session.key. The table affects the piano roll only. No synth or hardware changes.",
                    json!({"before":id,"scl":{"type":"string","minLength":0,"maxLength":200},"kbm":{"type":"string","minLength":0,"maxLength":200}}),
                ),
                (
                    "music.pattern_store",
                    "Save or clear one session pattern bank (0..7). Supply the exact current music.snapshot.patterns[bank] as before. Each of up to 8 rows is [key,channel,size,step,v0,g0,a0,...,v15,g15,a15]. Key 0..127, channel 0..15, cycle size 1..16, step in ticks (120/240/480/960/1920). Cell velocity 0..127 (0 rest), gate 1..100 percent, accent 0..127 added to velocity. Short cycles retain hidden cells.",
                    json!({"bank":int(0,7),"before":pattern,"after":pattern}),
                ),
                (
                    "music.sequence",
                    "Insert saved patterns as one native MIDI edit. Tick is relative to the clip. Each section is [bank 0..7, span in ticks, repeats 1..256]. Rows loop independently, phase resets each repeat. Up to 1024 notes. Reject collisions and partial tails. Linked clips share these notes. Later bank changes do not affect them.",
                    json!({"clip":id,"tick":int(0,1000000000),"sections":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"array","minItems":3,"maxItems":3,"items":int(0,1000000000)}}}),
                ),
                (
                    "music.notes",
                    "Atomically insert, change, copy or remove notes in one linked clip. For insert use empty before and 1..1024 new after rows. Use exact [tick,key,length,velocity,channel,release] rows from music.snapshot for before. Supply one after row per note in the same order, preserving release velocity. For remove send an empty after array. For voicing replace one single-channel chord (1..16 pitches within 15 ticks of the new attack), preserving release velocity at common pitches. Reject overlaps and stale notes.",
                    json!({"clip":id,"mode":{"type":"string","enum":["change","copy","remove","voicing","insert"]},"before":chord(0),"after":chord(0)}),
                ),
                (
                    "music.add",
                    "Insert a note in the shared MIDI source of this clip while stopped.",
                    add,
                ),
                (
                    "music.remove",
                    "Delete one note at exact clip tick, channel and key, including linked repeats.",
                    note,
                ),
                (
                    "music.change",
                    "Move and resize one shared note. to is the new clip tick, pitch the new key.",
                    change,
                ),
                (
                    "music.locate",
                    "Locate an absolute session tick through Ardour's current tempo map. Resume only if already rolling.",
                    json!({"tick":int(0,1000000000)}),
                ),
                (
                    "music.clock",
                    "Enable MIDI Clock output in this isolated JACK process until it closes. No port is connected automatically.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "music.cc",
                    "Write a controller point at an exact clip tick. Use -1 to remove. Use music.program for bank selectors CC0/32. Linked repeats share the edit.",
                    json!({"clip":id,"channel":int(0,15),"tick":int(0,1000000000),"controller":int(0,119),"value":int(-1,127)}),
                ),
                (
                    "music.interpolation",
                    "Change how existing MIDI control points play between events on the whole linked source. Read clip.interpolation for [kind,number,channel,style]. Number is the controller for cc, the note for poly or -1 for pitch and pressure. Supply the current style as before. Requires stopped transport.",
                    json!({"clip":id,"channel":int(0,15),"kind":{"type":"string","enum":["cc","pitch","poly","pressure"]},
                           "number":int(-1,127),"before":{"type":"string","enum":["linear","discrete"]},"after":{"type":"string","enum":["linear","discrete"]}}),
                ),
                (
                    "music.expression",
                    "Write a point at a clip tick before the instrument. Use pitch (0..16383, center 8192) or pressure (0..127) with key=-1. For poly pressure use key=0..127 and value=0..127. Set value=-1 to delete. Channel 0..15. Linked repeats share the edit.",
                    json!({"clip":id,"channel":int(0,15),"tick":int(0,1000000000),
                           "kind":{"type":"string","enum":["pitch","pressure","poly"]},
                           "key":int(-1,127),"value":int(-1,16383)}),
                ),
                (
                    "music.program",
                    "Edit bank select MSB, LSB and program at a clip tick as one native patch change. Values 0..127, channel 0..15. Use program=-1 to delete. Linked repeats share the edit.",
                    json!({"clip":id,"channel":int(0,15),"tick":int(0,1000000000),
                           "bank_msb":int(0,127),"bank_lsb":int(0,127),"program":int(-1,127)}),
                ),
                (
                    "music.tempo",
                    "Set quarter notes per minute on a single constant tempo map.",
                    json!({"bpm":int(30,300)}),
                ),
                (
                    "music.meter",
                    "Set numerator on a single constant meter map.",
                    json!({"beats":int(1,16)}),
                ),
                (
                    "music.scene",
                    "Launch a populated zero-based Ardour cue row, or stop clips with -1.",
                    json!({"row":int(-1,127)}),
                ),
                (
                    "music.bus",
                    "Set a native bus fader in the working copy. Linear gain.",
                    json!({"bus":id,"gain":{"type":"number","minimum":0,"maximum":16}}),
                ),
                (
                    "export.start",
                    "Export current stopped mix to a new folder under the copy's export directory. Empty routes means master. Each supplied ID produces one stem. Sample interval [start,end), 32 means float (no FLAC/dither). Read session.status.export for progress and relative names.",
                    json!({"start":frame,"end":frame,"routes":{"type":"array","maxItems":32,"items":id},
                    "format":{"type":"string","enum":["wav","bwf","flac","aiff","caf","w64"]},"bits":{"type":"integer","enum":[16,24,32]},
                    "normalize":{"type":"boolean"},"peak":{"type":"number","minimum":-60,"maximum":0},
                    "dither":{"type":"boolean"},"label":{"type":"string","minLength":1,"maxLength":96}}),
                ),
                (
                    "export.smf",
                    "Combine MIDI outputs in one file at the chosen PPQN. Type 0 merges ports in request order. Type 1 keeps one track per output and a conductor track. Includes the session tempo and meter in the sample interval [start,end). Requires stepped tempos without BBT markers. Channels are preserved. Watch session.status.export for the resulting file.",
                    json!({"start":frame,"end":frame,"routes":{"type":"array","minItems":1,"maxItems":32,"uniqueItems":true,"items":id},
                    "smf_type":int(0,1),"ppqn":int(24,32767),"label":{"type":"string","minLength":1,"maxLength":96}}),
                ),
                (
                    "export.midi",
                    "Export MIDI from each named single MIDI output into its own Standard MIDI File. Provide a stopped session, one to 32 distinct routes, a sample interval [start,end), and a folder label. This exports events at the output, not instrument audio. Watch session.status.export for completion.",
                    json!({"start":frame,"end":frame,"routes":{"type":"array","minItems":1,"maxItems":32,"items":id},
                    "label":{"type":"string","minLength":1,"maxLength":96}}),
                ),
                (
                    "export.loudness",
                    "Analyze the stopped stereo master over sample interval [start,end). Saves current changes in the private working copy. Does not publish a file or change gain. Poll session.status.export for progress and measurement.",
                    json!({"start":frame,"end":frame}),
                ),
                (
                    "export.analysis",
                    "Read the last completed master loudness analysis, including integrated, short-term and momentary LUFS arrays sampled at uniform intervals. Null means no measurement. Check current before using the result.",
                    json!({}),
                ),
                (
                    "console.room",
                    "Add or remove the native stereo monitor section after the master on stopped transport. Keep the selected device pair and the main export path.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.room_switch",
                    "Channel 0 controls the whole monitor (cut, dim, mono). Use 1 for left and 2 for right (cut, dim, invert, solo).",
                    json!({"control":{"type":"string","enum":["cut","dim","mono","invert","solo"]},"channel":int(0,2),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.room_listen",
                    "Solo in place, pre-fader or after-fader listen for this engine. Turn off active solos first.",
                    json!({"mode":{"type":"string","enum":["sip","pfl","afl"]}}),
                ),
                (
                    "console.room_level",
                    "Linear monitor gain, attenuation (0.1 to 1), solo boost (0 to +10 dB), or unsoloed SiP background (0 to 1 for this engine).",
                    json!({"control":{"type":"string","enum":["gain","attenuation","boost","background"]},"value":{"type":"number","minimum":0,"maximum":4}}),
                ),
                (
                    "console.master_volume",
                    "Set Ardour's separate master output gain in dB. Stopped, post-fader output only. Does not change the fader or its automation.",
                    json!({"db":{"type":"number","minimum":-40,"maximum":40}}),
                ),
                (
                    "export.cancel",
                    "Cancel the current analysis, audio or MIDI export and discard unfinished files. Already completed exports are retained.",
                    json!({}),
                ),
                (
                    "transport.punch",
                    "Configure native punch boundaries on a stopped session. Does not arm, start capture or connect an input.",
                    json!({"in_enabled":{"type":"boolean"},"out_enabled":{"type":"boolean"}}),
                ),
                (
                    "transport.set_loop",
                    "Place or move the native loop markers, in session samples. Requires stopped transport.",
                    json!({"start":frame,"end":frame}),
                ),
                (
                    "transport.set_punch",
                    "Place the punch range in session samples. Does not enable recording or punch in/out.",
                    json!({"start":frame,"end":frame}),
                ),
                (
                    "transport.loop",
                    "Start native loop playback or leave loop mode and keep rolling.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "transport.preroll",
                    "Play from before the stopped playhead and return to it on stop. No recording. Time in seconds or local bars.",
                    json!({"lead":{"type":"string","enum":["half","one","two","five","bar","bars"]}}),
                ),
                (
                    "transport.shuttle",
                    "Audible signed playback rate for linear transport. Zero stops, otherwise absolute speed must be 1/16 through 2. Does not change the default speed.",
                    json!({"speed":{"type":"number","minimum":-2,"maximum":2}}),
                ),
                (
                    "transport.play_range",
                    "Play once from start through end (exclusive), in session samples.",
                    json!({"start":frame,"end":frame}),
                ),
                (
                    "transport.play_from",
                    "Play from this sample and return to the previous stopped position on stop.",
                    json!({"frame":frame}),
                ),
                (
                    "session.key",
                    "Set the project tonic (0=C) and one registered 12-tone interval mask from music.snapshot.properties.key.modes. This does not transpose any notes.",
                    json!({"root":int(0,11),"intervals":int(1,4095)}),
                ),
                (
                    "session.timecode",
                    "Choose the Ardour timecode display format. Does not resample or move media. Read music.snapshot.properties for the current format.",
                    json!({"format":{"type":"string","enum":["23.976","24","24.975","25","29.97","29.97df","29.97000","29.97000df","30","30df","59.94","60"]}}),
                ),
                (
                    "session.timecode_offset",
                    "Display offset in session samples. Positive values advance the displayed clock, without moving audio. At most one day.",
                    json!({"samples":int(-4147200000,4147200000)}),
                ),
                (
                    "session.option",
                    "Set one session property. region_fades changes playback, show_fades changes handles only. Recording and MIDI creation options affect future takes and regions.",
                    json!({"key":{"type":"string","enum":["transport_fades","monitor_fades","region_fades","show_fades","number","take","midi_opaque","count_in","bridge_midi","bridge_busses","bridge_master","bridge_rec","bridge_mute","bridge_solo","bridge_monitor","bridge_fader","bridge_name"]},"enabled":{"type":"boolean"}}),
                ),
                (
                    "session.take_name",
                    "Set the prefix for the next recording. Ardour increments a trailing number after the take. Enable the take option to use it.",
                    json!({"name":{"type":"string","maxLength":128}}),
                ),
                (
                    "session.media",
                    "Set native audio format for future recordings. Existing media and export settings remain intact. 32 is floating point, FLAC requires integer PCM.",
                    json!({"file":{"type":"string","enum":["bwf","mbwf","wav","w64","caf","rf64","rf64wav","flac"]},"bits":{"type":"integer","enum":[16,24,32]}}),
                ),
                (
                    "transport.auto_return",
                    "Set Ardour Auto Return in the stopped working copy.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "transport.metronome",
                    "Set the native metronome for this audio process only.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "transport.panic",
                    "Send native MIDI panic. Does not stop the transport.",
                    json!({}),
                ),
                (
                    "transport.monitor",
                    "Choose the default session monitoring mask. 0 automatic, 1 input, 2 disk, 3 both. Explicit track monitoring takes priority.",
                    json!({"choice":int(0,3)}),
                ),
                (
                    "transport.auto_input",
                    "Set Ardour Auto Input for automatic monitoring. Does not change Auto Play, wire ports or arm tracks.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "transport.auto_play",
                    "Set session Auto Play for cue jumps. Requires stopped transport. Never enables monitoring or recording.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "automation.snapshot",
                    "Read track fader curve in absolute session samples, Play and edit flags.",
                    json!({"track":id}),
                ),
                (
                    "automation.prepare",
                    "Select a one-shot fader mode for the next explicit Play. No roll, capture or project edit. Mode none clears this track.",
                    json!({"track":id,"mode":{"type":"string","enum":["touch","latch","write","none"]}}),
                ),
                (
                    "automation.pass_start",
                    "Roll a single stopped audio track fader in touch, latch or write mode. No microphone capture. Stop to commit one undoable pass. Reading the existing curve must be enabled if nonempty.",
                    json!({"track":id,"mode":{"type":"string","enum":["touch","latch","write"]}}),
                ),
                (
                    "automation.touch",
                    "Move just the fader selected for this pass. Linear gain, 1 means unity. Set held to false on release. Latch keeps writing after release.",
                    json!({"track":id,"held":{"type":"boolean"},"value":{"type":"number","minimum":0,"maximum":16}}),
                ),
                (
                    "automation.insert_prepare",
                    "Arm all eligible controls of one active insert for one explicit Play. Mode none clears this insert-wide preparation.",
                    json!({"track":id,"slot":id,"mode":{"type":"string","enum":["touch","latch","write","none"]}}),
                ),
                (
                    "automation.insert_pass",
                    "Start playback with all eligible controls of one insert armed. Touch and latch leave untouched controls alone. Write replaces every eligible curve during this pass.",
                    json!({"track":id,"slot":id,"mode":{"type":"string","enum":["touch","latch","write"]}}),
                ),
                (
                    "automation.insert_touch",
                    "Supply a control gesture on an insert-wide pass. Distinct indices with equally many interface positions, 0..1. Release the same indices with held=false.",
                    json!({"track":id,"slot":id,"held":{"type":"boolean"},
                        "indices":{"type":"array","minItems":1,"maxItems":512,"uniqueItems":true,"items":{"type":"integer","minimum":0,"maximum":65535}},
                        "values":{"type":"array","minItems":1,"maxItems":512,"items":{"type":"number","minimum":0,"maximum":1}}}),
                ),
                (
                    "automation.strip_prepare",
                    "Arm a mixer automation lane for the next explicit Play. Use fader index 1 Trim, 2 Mute, 3 Pan, 4 Width or send index 0 Level. Mode none disarms the matching port.",
                    json!({"track":id,"slot":id,"index":int(0,4),"mode":{"type":"string","enum":["touch","latch","write","none"]}}),
                ),
                (
                    "automation.strip_pass",
                    "Start linear playback and record one eligible mixer lane. For main track gain use automation.pass_start. Other pan axes share playback mode but keep their curves.",
                    json!({"track":id,"slot":id,"index":int(0,4),"mode":{"type":"string","enum":["touch","latch","write"]}}),
                ),
                (
                    "automation.strip_touch",
                    "Set the armed mixer control in lane coordinates 0..1. Release with held=false. A mute switch stays latched through stop.",
                    json!({"track":id,"slot":id,"index":int(0,4),"held":{"type":"boolean"},"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "automation.plugin_prepare",
                    "Select an insert control for the next explicit Play. Track is the route ID. Mode none disarms only this parameter. No session edit.",
                    json!({"track":id,"slot":id,"index":{"type":"integer","minimum":0,"maximum":65535},"mode":{"type":"string","enum":["touch","latch","write","none"]}}),
                ),
                (
                    "automation.plugin_pass",
                    "Start linear playback and write one insert parameter. Track is the route ID. One undo on Stop. Existing automation must be playing or empty.",
                    json!({"track":id,"slot":id,"index":{"type":"integer","minimum":0,"maximum":65535},"mode":{"type":"string","enum":["touch","latch","write"]}}),
                ),
                (
                    "automation.plugin_touch",
                    "Move only the armed insert control in interface coordinates 0..1. Release with held=false. A latch keeps writing until stop.",
                    json!({"track":id,"slot":id,"index":{"type":"integer","minimum":0,"maximum":65535},"held":{"type":"boolean"},"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "automation.pass_end",
                    "Stop the fader or insert pass. Cancel restores the original curve and leaves undo/redo intact, otherwise return to Play.",
                    json!({"cancel":{"type":"boolean"}}),
                ),
                (
                    "automation.range",
                    "Offset track fader across regions by dB, absolute [start,end), protected transitions.",
                    json!({"track":id,"start":frame,"end":frame,"db":{"type":"number","minimum":-60,"maximum":24},"ramp_ms":{"type":"number","minimum":0,"maximum":5000}}),
                ),
                (
                    "automation.follow",
                    "Move track automation with audio regions on the same playlist. Replaces destination points. Window preference, enabled by default, does not affect history.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "automation.splice",
                    "Copy, cut, delete, paste or offset track gain. Absolute samples. For paste use end=start. Delta is dB for offset, zero otherwise.",
                    json!({"track":id,"start":frame,"end":frame,"mode":curve_edit,"delta":{"type":"number","minimum":-60,"maximum":24}}),
                ),
                (
                    "automation.draw",
                    "Draw one automation stroke. Supply strictly increasing absolute sample times and matching linear gains. The native list adds guard points.",
                    json!({"track":id,"times":times,"values":levels(16.)}),
                ),
                (
                    "automation.points",
                    "Edit existing points on a fader, absolute samples and linear gain. Move inclusive [first,last] by at-from, setting all levels only when write=true.",
                    json!({"track":id,"first":frame,"last":frame,"from":frame,"at":frame,"value":amp,"write":{"type":"boolean"}}),
                ),
                (
                    "automation.step",
                    "Hold previous fader gain to the sample before at and apply the new linear gain at that sample.",
                    json!({"track":id,"at":frame,"gain":amp}),
                ),
                (
                    "automation.point",
                    "Set fader point with from=at or move existing point. Absolute samples and linear gain.",
                    json!({"track":id,"from":frame,"at":frame,"gain":amp}),
                ),
                (
                    "automation.remove_point",
                    "Remove interior fader point at absolute sample from.",
                    json!({"track":id,"from":frame}),
                ),
                (
                    "automation.enable",
                    "Enable Play or switch to manual without deleting automation.",
                    json!({"track":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "automation.reset",
                    "Clear the track fader curve and return to manual.",
                    json!({"track":id}),
                ),
                (
                    "clip.snapshot",
                    "Region, source IDs, locks and native curves as [region sample, linear gain] points.",
                    json!({"region":id}),
                ),
                (
                    "clip.inbox",
                    "List regular audio and SMF 0/1 files in the session Import folder by filename.",
                    json!({}),
                ),
                (
                    "clip.import",
                    "Copy audio or a batch of MIDI files from clip.inbox into the session. Use a track ID for consecutive placement, new for parallel tracks, sources for the source list.",
                    json!({"track":id,"at":frame,"files":{"type":"array","minItems":1,"maxItems":16,"uniqueItems":true,"items":{"type":"string","minLength":1,"maxLength":128}}}),
                ),
                (
                    "clip.import_pcm",
                    "Copy selected PCM audio from clip.inbox using explicit offline Rust conversion to the session rate. Choose standard or high quality. Converted files are float WAV. Valid BWF TimeReference is rescaled but placement uses at. Same rate bypasses conversion. One undo.",
                    json!({"track":id,"at":frame,"quality":{"type":"string","enum":["standard","high"]},"files":{"type":"array","minItems":1,"maxItems":16,"uniqueItems":true,"items":{"type":"string","minLength":1,"maxLength":128}}}),
                ),
                (
                    "clip.import_bwf",
                    "Place each stamped WAV/RF64 at its BWF TimeReference in the session sample clock. A track ID or new. An absent, invalid or out-of-range timestamp aborts the whole batch. No implicit playhead fallback.",
                    json!({"track":id,"quality":{"type":"string","enum":["native","standard","high"]},"files":{"type":"array","minItems":1,"maxItems":16,"uniqueItems":true,"items":{"type":"string","minLength":1,"maxLength":128}}}),
                ),
                (
                    "clip.import_midi",
                    "Copy metrical SMF from clip.inbox. New parallel tracks, current MIDI track ID for consecutive placement, or sources. Split each track by channel if requested. Use the existing tempo map.",
                    json!({"track":id,"at":frame,"files":{"type":"array","minItems":1,"maxItems":16,"uniqueItems":true,"items":{"type":"string","minLength":1,"maxLength":128}},"instrument":{"enum":["none","reasonable"],"type":"string"},"split":{"type":"boolean"}}),
                ),
                (
                    "clip.sources",
                    "List up to 256 whole-file regions, including unused audio takes and MIDI sources. Use the region id for clip.place, never a path.",
                    json!({"first":{"type":"integer","minimum":0,"maximum":4294967295u64}}),
                ),
                (
                    "clip.bounce",
                    "Bounce [start,end) to a whole-file audio source per track while stopped. replace additionally consolidates that range. processed prints the chain before main outputs. Existing processors stay enabled.",
                    json!({"tracks":lanes,"start":frame,"end":frame,"processed":{"type":"boolean"},"replace":{"type":"boolean"},"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "clip.place",
                    "Place a whole-file audio or MIDI region, or a copy of an active audio region, at an absolute sample. MIDI copies share their source. Preserves the clipboard.",
                    json!({"region":id,"track":id,"at":frame}),
                ),
                (
                    "clip.tags",
                    "Set or clear the tags of an active audio region. Up to 256 UTF-8 bytes.",
                    json!({"region":id,"tags":{"type":"string","minLength":0,"maxLength":256}}),
                ),
                (
                    "clip.stash",
                    "Copy one region to this session's audio clipboard. With cut=true, remove that region in one edit.",
                    json!({"region":id,"cut":{"type":"boolean"}}),
                ),
                (
                    "clip.collect",
                    "Copy all overlapping layers in [start,end), keeping gaps. With cut=true, clear that interval in one edit.",
                    json!({"track":id,"start":frame,"end":frame,"cut":{"type":"boolean"}}),
                ),
                (
                    "clip.paste",
                    "Paste an independent copy of the session audio clipboard on one track at an absolute sample.",
                    json!({"track":id,"at":frame}),
                ),
                (
                    "clip.objects",
                    "Copy, cut, mute, unmute, delete, invert polarity, toggle opacity, explicitly group or ungroup audio region IDs, reset signed gain to +1, reset envelope points without changing active states or invert each active state. List exactly the occupied tracks in clipboard order.",
                    json!({"tracks":lanes,"regions":lanes,"mode":{"type":"string","enum":["copy","cut","mute","unmute","delete","invert","toggle_opaque","group","ungroup","unity","reset_envelope","toggle_envelope"]}}),
                ),
                (
                    "clip.relocate",
                    "Move or duplicate a region set. Map tracks to targets one to one. The earliest region starts at absolute sample at.",
                    json!({"tracks":lanes,"regions":lanes,"targets":lanes,"at":frame,"copy":{"type":"boolean"}}),
                ),
                (
                    "clip.reverse",
                    "Reverse selected audio regions into new sources at the same positions, preserving the original files. One undo.",
                    json!({"tracks":lanes,"regions":lanes}),
                ),
                (
                    "clip.timefx",
                    "Offline StaffPad (duration) or Rubber Band (pitch/formants). Set first region duration in samples (0 keeps duration, otherwise 25-400%). Apply ratio to all selected regions. Optional pitch in cents, preserve formants and anchor right edge when true. Supply all fields.",
                    json!({"tracks":lanes,"regions":lanes,"length":frame,"cents":{"type":"number","minimum":-2400,"maximum":2400},"formants":{"type":"boolean"},"fixed_end":{"type":"boolean"}}),
                ),
                (
                    "clip.normalize",
                    "Normalize stopped audio regions to sample or true peak with optional RMS and LUFS ceilings. Each=true measures separate targets. Supply all fields even for disabled ceilings.",
                    json!({"tracks":lanes,"regions":lanes,"each":{"type":"boolean"},"true_peak":{"type":"boolean"},"peak":{"type":"number","minimum":-112,"maximum":0},"rms":{"type":"number","minimum":-112,"maximum":0},"lufs":{"type":"number","minimum":-48,"maximum":0},"use_rms":{"type":"boolean"},"use_lufs":{"type":"boolean"}}),
                ),
                (
                    "clip.level",
                    "Adjust gain in dB relative to each selected region, preserving polarity. One undo.",
                    json!({"tracks":lanes,"regions":lanes,"db":{"type":"number","minimum":-60,"maximum":24}}),
                ),
                (
                    "clip.time",
                    "Delete or cut time on explicit audio tracks, closing gaps. Insert splits crossing regions and opens one gap. Track automation, markers and MIDI retain their positions.",
                    json!({"tracks":lanes,"ranges":spans,"mode":{"type":"string","enum":["cut","delete","insert"]}}),
                ),
                (
                    "clip.selection",
                    "Apply one edit to all selected audio lanes and the union of [start,end) sample pairs. Keep gaps on copy.",
                    json!({"tracks":lanes,"ranges":spans,"mode":{"type":"string","enum":["split","mute","unmute","delete","copy","cut"]}}),
                ),
                (
                    "clip.ripple_paste",
                    "Paste clipboard lanes in order and shift later starts by the copied span on receiving tracks. With all_audio also shift other audio tracks.",
                    json!({"tracks":lanes,"at":frame,"all_audio":{"type":"boolean"}}),
                ),
                (
                    "clip.paste_group",
                    "Paste clipboard lanes in order, at one sample position. Provide at least as many destination track IDs as source lanes.",
                    json!({"tracks":lanes,"at":frame}),
                ),
                (
                    "clip.interval",
                    "Edit the interval [start,end) on every audio layer of one track, without ripple. One undo step.",
                    json!({"track":id,"start":frame,"end":frame,"mode":{"type":"string","enum":["split","mute","unmute","delete"]}}),
                ),
                (
                    "clip.layer",
                    "Change this audio region's stacking order within its playlist.",
                    json!({"region":id,"direction":{"type":"string","enum":["top","up","down","bottom"]}}),
                ),
                (
                    "clip.opaque",
                    "Opaque regions cover the takes underneath. Transparent regions mix them in.",
                    json!({"region":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "clip.position_lock",
                    "Set the native region position lock. Other protection flags are never cleared.",
                    json!({"region":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "clip.slip",
                    "Set the source sample offset without moving or resizing the timeline region.",
                    json!({"region":id,"offset":frame}),
                ),
                (
                    "clip.sync",
                    "Set a source-bound sync point at an absolute sample inside the region.",
                    json!({"region":id,"at":frame}),
                ),
                (
                    "clip.clear_sync",
                    "Remove the region sync point.",
                    json!({"region":id}),
                ),
                (
                    "clip.rename",
                    "Rename this region, leaving its source unchanged. Up to 256 UTF-8 bytes.",
                    json!({"region":id,"name":{"type":"string","minLength":1,"maxLength":256}}),
                ),
                (
                    "clip.transfer",
                    "Move or copy an audio region to another audio track at an absolute sample.",
                    json!({"region":id,"track":id,"at":frame,"copy":{"type":"boolean"}}),
                ),
                (
                    "clip.move",
                    "Move region on its playlist to absolute session sample at.",
                    json!({"region":id,"at":frame}),
                ),
                (
                    "clip.copy",
                    "Copy region to absolute session sample at.",
                    json!({"region":id,"at":frame}),
                ),
                (
                    "clip.split",
                    "Split at absolute session sample. Both pieces need 64 samples.",
                    json!({"region":id,"at":frame}),
                ),
                (
                    "clip.delete",
                    "Remove one region from its playlist, preserving media.",
                    json!({"region":id}),
                ),
                (
                    "clip.trim_edges",
                    "Trim selected audio regions at a session sample or to neighboring regions. Previous uses the prior end. Next uses the next start minus one domain unit. One undo.",
                    json!({"tracks":lanes,"regions":lanes,"at":frame,"edge":{"type":"string","enum":["front","back","previous","next"]}}),
                ),
                (
                    "clip.trim_fade",
                    "Trim one region edge while preserving its inner fade anchor. Absolute session samples [start,end).",
                    json!({"region":id,"start":frame,"end":frame}),
                ),
                (
                    "clip.trim",
                    "Trim to absolute session samples [start,end), within source bounds.",
                    json!({"region":id,"start":frame,"end":frame}),
                ),
                (
                    "clip.mute",
                    "Set region mute.",
                    json!({"region":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "clip.gain",
                    "Set linear region gain. Negative inverts polarity.",
                    json!({"region":id,"gain":{"type":"number","minimum":-16,"maximum":16}}),
                ),
                (
                    "clip.inspect",
                    "Read the native raw sample peak, source basenames, Region FX chain, ports and fade order on a stopped audio region. Combine with clip.snapshot.",
                    json!({"region":id}),
                ),
                (
                    "clip.fx_curve_draw",
                    "Draw Region FX automation. Supply strictly increasing region-relative sample times and matching normalized control values. The native list adds guard points.",
                    json!({"region":id,"slot":id,"index":int(0,65535),"times":times,"values":levels(1.)}),
                ),
                (
                    "clip.fx_curve_step",
                    "Hold the previous Region FX value until the sample before at. Set a normalized target at that region-relative sample.",
                    json!({"region":id,"slot":id,"index":int(0,65535),"at":frame,"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "clip.fx_curve_point",
                    "Add (from=at) or move one Region FX point in samples relative to the region. Endpoints stay at 0 and length. Value is normalized. Requires stop.",
                    json!({"region":id,"slot":id,"index":int(0,65535),"from":frame,"at":frame,"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "clip.fx_curve_range",
                    "Set one Region FX control over a region-relative sample range with two ramps, retaining the curve outside. Normalized value. Requires stop.",
                    json!({"region":id,"slot":id,"index":int(0,65535),"start":frame,"end":frame,"value":{"type":"number","minimum":0,"maximum":1},"ramp_ms":int(0,5000)}),
                ),
                (
                    "clip.fx_curve_remove",
                    "Remove an interior Region FX point at its region-relative sample. Requires stop.",
                    json!({"region":id,"slot":id,"index":int(0,65535),"from":frame}),
                ),
                (
                    "clip.fx_curve_mode",
                    "Play or suspend Region FX automation, or reset to a constant curve and manual mode. Requires stop.",
                    json!({"region":id,"slot":id,"index":int(0,65535),"mode":{"type":"string","enum":["manual","play","clear"]}}),
                ),
                (
                    "workspace.region_line",
                    "Display one Region FX parameter on its waveform in Draw mode. Set slot to an empty string and index 0 to show gain again. Read workspace.status.region_line once loaded.",
                    json!({"region":id,"slot":{"type":"string","minLength":0,"maxLength":64},"index":int(0,65535)}),
                ),
                (
                    "clip.fx_list",
                    "Read only the ordered Region FX chain and fade order on a stopped audio region without analyzing PCM.",
                    json!({"region":id}),
                ),
                (
                    "clip.fx_parameter",
                    "Set one Region FX control with the native interface mapping (0..1).",
                    json!({"region":id,"slot":id,"index":int(0,65535),"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "clip.fx_insert",
                    "Append a bundled LV2 processor to a stopped audio region. Use a matching channel count and no external sidechain. Read the resulting slot from clip.inspect.chain.",
                    json!({"region":id,"uri":id}),
                ),
                (
                    "clip.fx_remove",
                    "Remove one region processor by stable slot ID. Its settings and order are undoable.",
                    json!({"region":id,"slot":id}),
                ),
                (
                    "clip.fx_move",
                    "Move one region processor to a zero-based final index in its region chain.",
                    json!({"region":id,"slot":id,"target":int(0,15)}),
                ),
                (
                    "clip.fx_values",
                    "Set distinct writable region LV2 ports in native units as one edit. Use clip.inspect.chain controls, matching indices and values.",
                    json!({"region":id,"slot":id,
                        "indices":{"type":"array","minItems":1,"maxItems":512,"uniqueItems":true,"items":int(0,65535)},
                        "values":{"type":"array","minItems":1,"maxItems":512,"items":{"type":"number","minimum":-3.403e38,"maximum":3.403e38}}}),
                ),
                (
                    "clip.fx_fade",
                    "Apply the region fades before (true) or after (false) its own processors.",
                    json!({"region":id,"before":{"type":"boolean"}}),
                ),
                (
                    "clip.properties",
                    "Apply an audio region property sheet as one undoable edit. Session start, source offset, length and relative sync in samples, signed linear gain. Use clip.inspect revision.",
                    json!({"region":id,"name":{"type":"string","minLength":1,"maxLength":256},
                        "preview_revision":frame,"start":frame,"length":int(1,1<<48),"offset":frame,
                        "marked":{"type":"boolean"},"sync_offset":frame,
                        "gain":{"type":"number","minimum":-16,"maximum":16},
                        "before_fx":{"type":"boolean"},"muted":{"type":"boolean"},"opaque":{"type":"boolean"}}),
                ),
                (
                    "clip.find_onsets",
                    "Analyze explicit audio regions with Ardour Rhythm Ferret. Return union times and per-region times in absolute session samples. Percussion: threshold dBFS, sensitivity %. Note: function 0..7, peak, silence dB, interval and gap ms.",
                    json!({"tracks":lanes,"regions":lanes,"mode":{"type":"string","enum":["percussion","note"]},
                        "threshold":{"type":"number","minimum":-80,"maximum":-6},
                        "sensitivity":{"type":"number","minimum":0,"maximum":100},
                        "function":int(0,7),"peak":{"type":"number","minimum":0,"maximum":1},
                        "silence":{"type":"number","minimum":-120,"maximum":0},
                        "interval":{"type":"number","minimum":0,"maximum":40},"gap":{"type":"number","minimum":0,"maximum":100}}),
                ),
                (
                    "clip.split_onsets",
                    "Split chosen audio regions together at distinct absolute samples from a reviewed analysis. Requires its revision. One undo.",
                    json!({"tracks":lanes,"regions":lanes,"preview_revision":frame,
                        "times":{"type":"array","minItems":1,"maxItems":2048,"uniqueItems":true,"items":frame}}),
                ),
                (
                    "clip.next_transient",
                    "Find the next or previous Ardour transient without moving. Empty regions searches the tracks, including region starts. Returns frame or null.",
                    json!({"tracks":lanes,"regions":{"type":"array","minItems":0,"maxItems":256,"uniqueItems":true,"items":id},"frame":frame,"forward":{"type":"boolean"}}),
                ),
                (
                    "clip.loudness",
                    "Ardour AnalysisGraph on stopped mono/stereo playlists or regions. Use regions or sorted disjoint ranges. One tab per region or track/range pair. At most 8 tabs and 300 channel seconds. With graphs=true include signed peaks and spectrum_hex (800x200, rows top down, 00=-120 to ff=0).",
                    json!({"tracks":{"type":"array","minItems":1,"maxItems":8,"uniqueItems":true,"items":id},"regions":{"type":"array","maxItems":8,"uniqueItems":true,"items":id},"ranges":{"type":"array","maxItems":8,"items":{"type":"array","minItems":2,"maxItems":2,"items":frame}},"graphs":{"type":"boolean"}}),
                ),
                (
                    "clip.spectrum",
                    "Static FFT of stopped audio. Give tracks and exactly one of nonempty regions or sorted disjoint ranges. One row per selected region or track, before mixer inserts. mean, min and max contain 8191 bins in tenths of dB. Bin k is k*rate/size Hz. 300 channel seconds total.",
                    json!({"tracks":{"type":"array","minItems":1,"maxItems":8,"uniqueItems":true,"items":id},"regions":{"type":"array","maxItems":8,"uniqueItems":true,"items":id},"ranges":{"type":"array","maxItems":32,"items":{"type":"array","minItems":2,"maxItems":2,"items":frame}}}),
                ),
                (
                    "clip.find_silence",
                    "Preview silent gaps per audio region before processing. Threshold in dBFS, minimum and fade in samples. Returns region-relative half-open sample ranges.",
                    silence.clone(),
                ),
                (
                    "clip.strip_silence",
                    "Strip silent gaps from explicit regions using the native Ardour filter. Threshold in dBFS, minimum and fade in samples.",
                    silence,
                ),
                (
                    "clip.repeat",
                    "Duplicate audio regions after the group. Fractional times crop the last group to the requested fraction of its span.",
                    json!({"tracks":lanes,"regions":lanes,"times":{"type":"number","minimum":1,"maximum":1000000},"ripple":{"type":"string","enum":["off","selected","all_audio"]}}),
                ),
                (
                    "clip.repeat_ranges",
                    "Repeat selected sample ranges including gaps. Each copy begins one selection span later. Use fractional times for partial repeats.",
                    json!({"tracks":lanes,"ranges":spans,"times":{"type":"number","minimum":1,"maximum":1000000},"ripple":{"type":"string","enum":["off","selected","all_audio"]}}),
                ),
                (
                    "clip.fade_range",
                    "Crossfade audio region edges through selected sample ranges. May extend regions within their sources.",
                    json!({"tracks":lanes,"ranges":spans}),
                ),
                (
                    "clip.fades",
                    "Resize the same fade edge on selected regions, keeping each curve shape.",
                    json!({"tracks":lanes,"regions":lanes,"edge":{"type":"string","enum":["in","out"]},"length":int(64,1<<48)}),
                ),
                (
                    "clip.fade",
                    "Native region fade. Length in samples, 0 bypasses this edge, keep resizes current shape.",
                    json!({"region":id,"edge":{"type":"string","enum":["in","out"]},"shape":{"type":"string","enum":["keep","linear","power","fast","slow","symmetric"]},"length":frame}),
                ),
                (
                    "clip.envelope",
                    "Enable or bypass the region gain curve without losing points.",
                    json!({"region":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "clip.reset",
                    "Clear the region gain envelope and disable it.",
                    json!({"region":id}),
                ),
                (
                    "clip.splice",
                    "Copy, cut, delete, paste or offset region gain. Region-relative samples. For paste use end=start. Delta is dB for offset, zero otherwise.",
                    json!({"region":id,"start":frame,"end":frame,"mode":curve_edit,"delta":{"type":"number","minimum":-60,"maximum":24}}),
                ),
                (
                    "clip.draw",
                    "Draw one automation stroke. Supply strictly increasing region-relative sample times and matching linear gains. The native list adds guard points.",
                    json!({"region":id,"times":times,"values":levels(16.)}),
                ),
                (
                    "clip.points",
                    "Edit existing points on a region, relative samples and linear gain. Move inclusive [first,last] by at-from, setting all levels only when write=true.",
                    json!({"region":id,"first":frame,"last":frame,"from":frame,"at":frame,"value":amp,"write":{"type":"boolean"}}),
                ),
                (
                    "clip.step",
                    "Hold the prior envelope gain until the sample before the given region-relative sample, then apply gain.",
                    json!({"region":id,"at":frame,"gain":amp}),
                ),
                (
                    "clip.point",
                    "Add or replace with from=at, or move from to at. Region-relative samples and linear gain.",
                    json!({"region":id,"from":frame,"at":frame,"gain":amp}),
                ),
                (
                    "clip.remove_point",
                    "Remove interior gain point at region-relative sample from.",
                    json!({"region":id,"from":frame}),
                ),
                (
                    "clip.range",
                    "Offset envelope in [start,end) absolute samples by dB with guarded edges.",
                    json!({"region":id,"start":frame,"end":frame,"db":{"type":"number","minimum":-60,"maximum":24},"ramp_ms":{"type":"number","minimum":0,"maximum":5000}}),
                ),
                (
                    "console.snapshot",
                    "Ordered live strips, meters via session.status, processors and normalized controls.",
                    json!({}),
                ),
                (
                    "console.meter_type",
                    "Set Ardour meter ballistics and scale on the selected strip, its group, all strips of its kind, or all strips. Native route state with one undo. session.status.analysis.channels always carries sample peaks, indicators carries other audio readings in dB, midi_activity is normalized.",
                    json!({"route":id,"type":meter,"scope":{"type":"string","enum":["strip","group","kind","all"]}}),
                ),
                (
                    "console.meter_point",
                    "Select the native meter position on a strip or across the console as one undoable change.",
                    json!({"route":id,"point":{"type":"string","enum":["input","pre","post","output","custom"]},"all":{"type":"boolean"}}),
                ),
                (
                    "console.meter_reset",
                    "Clear the held peak on one strip or all strips. No project change.",
                    json!({"route":id,"all":{"type":"boolean"}}),
                ),
                (
                    "console.send",
                    "Add one native aux send to a bus without changing the main connection. Initial gain is zero.",
                    json!({"route":id,"target":id,"post":{"type":"boolean"}}),
                ),
                (
                    "console.foldback",
                    "Add, reposition or remove hidden sends from a list of mono or stereo tracks or buses. Route is the destination foldback bus. Requires stopped transport. New sends start at silence.",
                    json!({"route":id,"tracks":{"type":"array","items":id,"minItems":1,"maxItems":32,"uniqueItems":true},"mode":{"type":"string","enum":["pre","post","remove"]}}),
                ),
                (
                    "console.foldback_mix",
                    "Set all send levels feeding one foldback bus to unity, silence or their respective main fader values.",
                    json!({"route":id,"mode":{"type":"string","enum":["unity","silent","copy"]}}),
                ),
                (
                    "console.io_add",
                    "Add mono ACE EQ to a free audio input before recording, or to an audio output after the strip. Channel is zero-based. The outer JACK end is patched locally.",
                    json!({"route":id,"input":{"type":"boolean"},"channel":{"type":"integer","minimum":0,"maximum":255}}),
                ),
                (
                    "console.io_level",
                    "Set ACE EQ Master Gain in dB at an existing audio port. Use the slot ID and direction from io_processors.",
                    json!({"route":id,"slot":id,"input":{"type":"boolean"},"channel":{"type":"integer","minimum":0,"maximum":255},"value":{"type":"number","minimum":-20,"maximum":20}}),
                ),
                (
                    "console.io_remove",
                    "Remove a port effect after disconnecting its external port locally. Does not touch the strip's other channels.",
                    json!({"route":id,"slot":id,"input":{"type":"boolean"},"channel":{"type":"integer","minimum":0,"maximum":255}}),
                ),
                (
                    "console.port_insert",
                    "Add a bypassed, unpatched mono or stereo JACK insert while stopped. Inputs, returns, latency measurement and enable are available only in the local mixer.",
                    json!({"route":id,"post":{"type":"boolean"}}),
                ),
                (
                    "console.port_remove",
                    "Remove a bypassed external insert while stopped. Disconnect both sides in the local mixer first.",
                    json!({"route":id,"slot":id}),
                ),
                (
                    "console.send_external",
                    "Add an unpatched, silent stereo send to a mono/stereo audio route before or after its fader while stopped. JACK patching is local-only. Disconnect the external device in the mixer before removing the send.",
                    json!({"route":id,"post":{"type":"boolean"}}),
                ),
                (
                    "console.send_link",
                    "While stopped, link stereo send pan to the source strip or disengage the link. Use a send with aux.panning. Leaves gain and main strip pan untouched.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.send_pan",
                    "Set pan of an independent stereo aux or foldback send. Route is the source. Use slot.id with aux.panning.writable or cue_sends[].id with a pan. Center is 0.5.",
                    json!({"route":id,"slot":id,"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "console.send_gain",
                    "Set linear aux or foldback gain from silence to the send maximum.",
                    json!({"route":id,"slot":id,"value":{"type":"number","minimum":0,"maximum":16}}),
                ),
                (
                    "console.send_enable",
                    "Enable or bypass one native aux or foldback send.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.send_remove",
                    "Remove an aux send, retaining its native XML for undo.",
                    json!({"route":id,"slot":id}),
                ),
                (
                    "console.send_place",
                    "Move an aux send directly before the fader or to the end of the chain.",
                    json!({"route":id,"slot":id,"post":{"type":"boolean"}}),
                ),
                (
                    "console.mix_store",
                    "Store the current mixer in a numbered native mixer scene, replacing that slot. Not a cue row.",
                    json!({"slot":int(1,8),"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "console.mix_recall",
                    "Recall mixer scene for routes or [] for all. Excludes armed, monitoring, slaved and automated controls. One undo.",
                    json!({"slot":int(1,8),"routes":{"type":"array","minItems":0,"maxItems":256,"uniqueItems":true,"items":id}}),
                ),
                (
                    "console.mix_rename",
                    "Rename an occupied mixer scene.",
                    json!({"slot":int(1,8),"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "console.mix_clear",
                    "Clear one stored mixer scene, retaining live control values.",
                    json!({"slot":int(1,8)}),
                ),
                (
                    "console.gain",
                    "Set a route gain (linear, 1 is unity).",
                    json!({"route":id,"value":{"type":"number","minimum":0,"maximum":16}}),
                ),
                (
                    "console.panner",
                    "Select stereo balance or independent stereo position and width on compatible strips.",
                    json!({"route":id,"mode":{"type":"string","enum":["balance","stereo"]}}),
                ),
                (
                    "console.trim",
                    "Set the linear coefficient of the native input trim before inserts. 1 = unity.",
                    json!({"route":id,"value":{"type":"number","minimum":0.1,"maximum":10}}),
                ),
                (
                    "console.width",
                    "Set supported stereo panner width. Negative swaps channels. Limited to twice the nearest edge distance.",
                    json!({"route":id,"value":{"type":"number","minimum":-1,"maximum":1}}),
                ),
                (
                    "console.pan",
                    "Set pan position from left (0) to right (1) on supported strips.",
                    json!({"route":id,"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "console.mute",
                    "Set own mute on a route.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.monitor",
                    "Set track monitoring on existing ports. Choice 0 automatic, 1 input, 2 disk, 3 both. Selection requires track IDs including route, otherwise routes is empty. Excludes buses.",
                    json!({"route":id,"choice":int(0,3),"scope":{"type":"string","enum":["normal","single","inverse","selection","all"]},"routes":{"type":"array","maxItems":256,"items":id}}),
                ),
                (
                    "console.mute_point",
                    "Choose which delivery follows the route's mute switch. Changes only this bit.",
                    json!({"route":id,"point":{"type":"string","enum":["pre","post","listen","main","surround"]},"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.switch",
                    "Toggle mute or solo. For selection, supply all selected route IDs including route. Otherwise routes is empty. Exclusive requires enabled solo. All skips master.",
                    json!({"route":id,"control":{"type":"string","enum":["mute","solo"]},"scope":{"type":"string","enum":["normal","single","inverse","selection","all","exclusive"]},"enabled":{"type":"boolean"},"routes":{"type":"array","maxItems":256,"items":id}}),
                ),
                (
                    "console.solo",
                    "Set a route solo, excluding master.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.isolate",
                    "Keep this route audible during other solos. Sets its own solo isolation.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.safe",
                    "Lock or unlock changes to this route's solo.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.polarity",
                    "Set polarity inversion on one zero-based input channel.",
                    json!({"route":id,"channel":int(0,52),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.enable",
                    "Enable or bypass one effect on a route.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.curve_splice",
                    "Copy, cut, delete, paste or offset parameter automation. Absolute samples. For paste use end=start. Delta is relative knob travel for offset, zero otherwise.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"start":frame,"end":frame,"mode":curve_edit,"delta":{"type":"number","minimum":-1,"maximum":1}}),
                ),
                (
                    "console.curve_draw",
                    "Draw one automation stroke. Supply strictly increasing absolute sample times and matching normalized control values. The native list adds guard points.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"times":times,"values":levels(1.)}),
                ),
                (
                    "console.curve_values",
                    "Edit existing points on a strip or plugin, absolute samples and native control value. Move inclusive [first,last] by at-from, setting all levels only when write=true.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"first":frame,"last":frame,"from":frame,"at":frame,"value":{"type":"number","minimum":-1e20,"maximum":1e20},"write":{"type":"boolean"}}),
                ),
                (
                    "console.curve_step",
                    "Hold the previous value until one native time unit before the new point. Set the normalized target at the absolute sample. One undo.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"at":frame,"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "console.curve_point",
                    "Add (from=at) or move one plugin automation point. Samples follow the current tempo map. Value is normalized. Requires stop.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"from":frame,"at":frame,"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "console.curve_range",
                    "Set a plugin parameter over a span with two ramps, retaining the curve outside. Normalized value. Requires stop.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"start":frame,"end":frame,"value":{"type":"number","minimum":0,"maximum":1},"ramp_ms":int(0,5000)}),
                ),
                (
                    "console.curve_remove",
                    "Remove a point at its reported sample position. Last removal returns to manual. Requires stop.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"from":frame}),
                ),
                (
                    "console.insert_mode",
                    "Read or suspend every existing editable automation curve on the insert as one edit. Does not erase points.",
                    json!({"route":id,"slot":id,"mode":{"type":"string","enum":["manual","play"]}}),
                ),
                (
                    "console.curve_mode",
                    "Read an existing plugin curve, suspend without losing points or clear with undo. Requires stop.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"mode":{"type":"string","enum":["manual","play","clear"]}}),
                ),
                (
                    "session.recent",
                    "List up to 128 closed private sessions in this workspace. Paths are not exposed.",
                    json!({}),
                ),
                (
                    "session.create",
                    "Create a separate empty 48 kHz Ardour session with a stereo master. Keep this live instance active. The new session will appear in Recent.",
                    json!({"name":{"type":"string","minLength":1,"maxLength":80}}),
                ),
                (
                    "session.versions",
                    "List Ardour snapshot names in this working copy. These versions share the session's media.",
                    json!({}),
                ),
                (
                    "session.branch",
                    "Write a new named Ardour snapshot of the stopped working copy. Never replaces existing snapshots. Activate to continue saving there. The edit history stays live, creating a file has no destructive undo.",
                    json!({"name":{"type":"string","minLength":1,"maxLength":80},"activate":{"type":"boolean"}}),
                ),
                (
                    "console.presets",
                    "List factory and profile port presets for one indexed insert. Active means that all saved control values match. Library undo and redo are per URI.",
                    json!({"route":id,"slot":id}),
                ),
                (
                    "console.preset",
                    "Apply a port preset as one session edit, or manage this profile's presets for the same plugin. Use the existing name for apply/update/delete, a unique name for save, and new_name only for rename. Pass empty strings for unused names. Undo/redo here affect only this plugin's library. Use edit.undo after applying.",
                    json!({"route":id,"slot":id,"action":{"type":"string","enum":["apply","save","update","rename","delete","undo","redo"]},"name":{"type":"string","minLength":0,"maxLength":64},"new_name":{"type":"string","minLength":0,"maxLength":64}}),
                ),
                (
                    "console.values",
                    "Set several native control ports on the same insert as one undoable edit. Equal-length arrays. Every port must be distinct and writable.",
                    json!({"route":id,"slot":id,
                        "indices":{"type":"array","minItems":1,"maxItems":512,"uniqueItems":true,"items":int(0,65535)},
                        "values":{"type":"array","minItems":1,"maxItems":512,"items":{"type":"number","minimum":-3.403e38,"maximum":3.403e38}}}),
                ),
                (
                    "console.value",
                    "Set a control in native plugin units. Use bounds and flags in console.snapshot, normal to restore factory value.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"value":{"type":"number","minimum":-3.403e38,"maximum":3.403e38}}),
                ),
                (
                    "console.parameter",
                    "Set a writable effect control using a normalized interface value.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"value":{"type":"number","minimum":0,"maximum":1}}),
                ),
                (
                    "console.scene_link",
                    "Connect Ardour Scene out to a track MIDI input or disconnect it. Channel is the zero-based port, not the MIDI channel. Stopped, internal only, undoable, no auto-monitoring.",
                    json!({"route":id,"channel":int(0,255),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.keyboard_link",
                    "Connect or disconnect the internal virtual keyboard to a track's MIDI input. Zero-based MIDI port. Stopped, undoable, no auto-monitoring.",
                    json!({"route":id,"channel":int(0,255),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.midi_chase",
                    "Resume sustained notes when locating into a MIDI clip. Set the track's chase-notes flag. Stop and disarm first. The global permission in midi_chase.available is read-only.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.midi_filter",
                    "Set the native MIDI track channel filter for input (before recording) or playback (clips before instrument). Bit 0 is channel 1, bit 15 is channel 16. Use 65535 for all, any mask for filter, exactly one bit for force. Stop and disarm recording first.",
                    json!({"route":id,"source":{"type":"string","enum":["input","playback"]},
                           "mode":{"type":"string","enum":["all","filter","force"]},"mask":int(0,65535)}),
                ),
                (
                    "console.midi_patch",
                    "Set one internal MIDI connection from route/out to target/in. Zero-based MIDI ports, no external devices.",
                    json!({"route":id,"out":int(0,255),"target":id,"in":int(0,255),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.patch",
                    "Set one internal audio connection from route/out to target/in. Zero-based ports, no external devices.",
                    json!({"route":id,"out":int(0,255),"target":id,"in":int(0,255),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.patch_bank",
                    "Add, remove or replace consecutive internal wires in one undo. All indices zero-based, count=1..32, no crossing strip boundaries. For replace specify old_target and old_in explicitly. Others require old_target empty and old_in=0. Other connections are kept. Works while rolling.",
                    json!({"route":id,"out":int(0,255),"target":id,"in":int(0,255),"count":int(1,32),
                           "type":{"type":"string","enum":["audio","midi"]},"mode":{"type":"string","enum":["add","remove","replace"]},
                           "old_target":{"type":"string","minLength":0,"maxLength":64},"old_in":int(0,255)}),
                ),
                (
                    "console.pin",
                    "Wire audio on an effect. Zero-based instance and pin. For in/out, channel is the strip input/output. Sidechain inputs follow normal inputs. For thru, instance=0, pin=strip output and channel=strip input. An output has one driver.",
                    json!({"route":id,"slot":id,"path":{"type":"string","enum":["in","out","thru"]},"instance":int(0,63),"pin":int(0,511),"channel":int(0,127),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.soundfont",
                    "Replace a stereo ACE Reasonable Synth or ACE Fluid Synth with ACE Fluid Synth using a session Import file. Use a plain SF2 filename from music.snapshot.soundfonts. Stopped only. The bank is copied into the new insert for portable session recall.",
                    json!({"route":id,"slot":id,"file":{"type":"string","minLength":5,"maxLength":200}}),
                ),
                (
                    "console.instrument",
                    "Replace the bundled instrument on a stopped MIDI track, retaining its slot position. Use outputs=16 for octet and 2 for reasonable. Keep the first stereo pair. Disconnect other outputs before shrinking. Refuses incompatible downstream wiring.",
                    json!({"route":id,"slot":id,"instrument":{"type":"string","enum":["reasonable","octet"]},"outputs":{"type":"integer","enum":[2,16]}}),
                ),
                (
                    "console.pin_wire",
                    "Wire one audio or MIDI pin on an effect or instrument. Zero-based instance, pin and channel within type. For thru use instance 0, output pin and input channel. Replaces the previous output driver. Implicit MIDI bypass is protected. Audio-only wiring works during playback. One undo.",
                    json!({"route":id,"slot":id,"type":{"type":"string","enum":["audio","midi"]},"path":{"type":"string","enum":["in","out","thru"]},"instance":int(0,63),"pin":int(0,511),"channel":int(0,127),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.pin_map",
                    "Replace all wiring of one type. Stop transport for MIDI. Flatten incoming/outgoing by instance then plugin pin, thru by strip output. Values are zero-based channels or -1 for disconnected. Exact widths from console.snapshot. One driver per output. One undo.",
                    json!({"route":id,"slot":id,"type":{"type":"string","enum":["audio","midi"]},"instances":int(1,64),
                        "incoming":{"type":"array","maxItems":512,"items":int(-1,127)},
                        "outgoing":{"type":"array","maxItems":512,"items":int(-1,127)},
                        "thru":{"type":"array","maxItems":128,"items":int(-1,127)}}),
                ),
                (
                    "console.pan_bypass",
                    "While stopped, pass channels directly past the strip panner on a 3-32 channel delivery with matching width. Set enabled=false to restore panning.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.output_count",
                    "Add one disconnected audio output or remove the last unused one. Supply the resulting count, 1..32. Ordinary audio routes in flexible mode while stopped. Preserves existing assignments. Fails if a port is needed by a processor or has a saved connection.",
                    json!({"route":id,"count":int(1,32)}),
                ),
                (
                    "console.strict_io",
                    "Switch native strict audio I/O on the entire route while stopped. Requires mono/stereo automatic effects, stereo outputs and a stereo master. Rejects manual wiring, instruments and sidechains.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.pin_count",
                    "Set manual replication count for this insert, or 0 for automatic configuration.",
                    json!({"route":id,"slot":id,"count":int(0,64)}),
                ),
                (
                    "console.pin_ports",
                    "Add one audio input to the sidechain, or remove the last disconnected one. Supply the resulting count, 1..64. Enable sidechain first. Stop before changing port count.",
                    json!({"route":id,"slot":id,"count":int(1,64)}),
                ),
                (
                    "console.pin_sidechain",
                    "Add a native sidechain or remove an unconnected default sidechain.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.pin_key",
                    "On an automatic non-replicated mono/stereo sidechain effect, create one independent pre-fader send from source to each free detector port. Reject if any port is occupied. No changes to DSP controls. One undo.",
                    json!({"route":id,"slot":id,"source":id}),
                ),
                (
                    "console.pin_send",
                    "Add a pre-fader send from source to a free audio sidechain port on this effect. Use console.send_gain, console.send_place and console.send_remove on the resulting send.",
                    json!({"route":id,"slot":id,"source":id,"in":int(0,127)}),
                ),
                (
                    "console.pin_mix",
                    "Add an independent pre-fader send from a different source to an audio detector already fed exclusively by key sends. No other connections change. Stop first. Rejects duplicates.",
                    json!({"route":id,"slot":id,"source":id,"in":int(0,127)}),
                ),
                (
                    "console.pin_patch",
                    "Connect an internal route output to a sidechain input on this effect. Source output and sidechain port are zero based.",
                    json!({"route":id,"slot":id,"source":id,"out":int(0,255),"in":int(0,127),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.pin_memory",
                    "Store, explicitly replace, recall or erase a typed wiring snapshot on this insert, bank 0..2 (A..C). Store requires an empty bank. Recall restores audio and MIDI maps, replication and manual mode if channel counts and detector topology match. Leaves actual connections and DSP controls alone. Stop first. One undo.",
                    json!({"route":id,"slot":id,"bank":int(0,2),"mode":{"type":"string","enum":["store","replace","recall","erase"]}}),
                ),
                (
                    "console.pin_default",
                    "Reset the effect pin wiring to Ardour defaults without changing replication count.",
                    json!({"route":id,"slot":id}),
                ),
                (
                    "console.alias",
                    "Set a per-insert display name in the session. Empty name restores the original caption.",
                    json!({"route":id,"slot":id,"name":{"type":"string","minLength":0,"maxLength":256}}),
                ),
                (
                    "console.windows_editor",
                    "Show or close the native editor of a live Windows VST on the DAW Lab host display.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.insert",
                    "Insert an effect from console.snapshot.effects by uri (LV2 URI, VST2 ID or indexed VST3 class ID), before or after the fader.",
                    json!({"route":id,"uri":id,"post":{"type":"boolean"}}),
                ),
                (
                    "console.insert_chain",
                    "Insert 1–16 indexed effects in order, repeated identifiers allowed, before an existing processor ID or target=end. Transport stopped. One undo.",
                    json!({"route":id,"uris":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"string","minLength":1,"maxLength":256}},"target":id}),
                ),
                (
                    "console.insert_at",
                    "Insert an indexed effect by uri before a target processor ID, or use target=end.",
                    json!({"route":id,"uri":id,"target":id}),
                ),
                (
                    "console.clone_at",
                    "Copy effect values and parameter automation into a new instance before a target processor ID, or use target=end.",
                    json!({"route":id,"slot":id,"target":id}),
                ),
                (
                    "console.place",
                    "Move one effect, aux or custom meter to a compatible position before a target processor ID, or use target=end.",
                    json!({"route":id,"slot":id,"target":id}),
                ),
                (
                    "console.remove",
                    "Remove an effect without a sidechain, preserving native state for undo.",
                    json!({"route":id,"slot":id}),
                ),
                (
                    "console.clone",
                    "Copy a bundled effect with independent parameter automation to another strip.",
                    json!({"route":id,"slot":id,"post":{"type":"boolean"}}),
                ),
                (
                    "console.vca_create",
                    "Add Ardour VCA masters. Use VCA %n for native numbering. No signal ports.",
                    json!({"name":{"type":"string","minLength":1,"maxLength":128},"count":int(1,16)}),
                ),
                (
                    "console.vca_assign",
                    "Assign or detach a route or VCA child (vca:1 etc.) to a parent by number. Set number=0 and enabled=false to detach all parents. Stopped only.",
                    json!({"route":id,"number":int(0,2147483647),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.vca_gain",
                    "Adjust VCA gain in linear units (1 is unity). Read the effective gain including parents via console.snapshot.",
                    json!({"number":int(1,2147483647),"value":{"type":"number","minimum":0,"maximum":16}}),
                ),
                (
                    "console.vca_mute",
                    "Mute a VCA and its assigned members. Does not change each member's own mute.",
                    json!({"number":int(1,2147483647),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.vca_solo",
                    "Solo a VCA and its assigned members.",
                    json!({"number":int(1,2147483647),"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.vca_rename",
                    "Rename a VCA master without changing assignments.",
                    json!({"number":int(1,2147483647),"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "console.vca_remove",
                    "Remove an idle VCA with no assignments. Check removable in console.snapshot.",
                    json!({"number":int(1,2147483647)}),
                ),
                (
                    "console.create",
                    "Append audio tracks, buses or MIDI tracks with ACE Reasonable Synth in one edit. Use 1–8 inputs for audio, channels=1 for MIDI. Output width is at least two channels. Optional master connection alternates L/R, no physical patch.",
                    json!({"kind":{"type":"string","enum":["track","bus","midi"]},"name":{"type":"string","minLength":1,"maxLength":128},"channels":int(1,8),"count":int(1,16),"master":{"type":"boolean"}}),
                ),
                (
                    "console.create_at",
                    "Create channels in one edit. Use target route ID for before/after, empty string for first/last. MIDI takes one input. Instrument none requires master=false for MIDI, reasonable supplies stereo audio, octet supplies eight discrete stereo pairs on MIDI tracks (master=true sums all pairs). Audio always requires instrument none. Foldback needs one or two channels, at=last, master=false.",
                    json!({"kind":{"type":"string","enum":["track","bus","midi","midi_bus","foldback"]},"name":{"type":"string","minLength":1,"maxLength":128},"channels":int(1,8),"count":int(1,16),"master":{"type":"boolean"},"at":{"type":"string","enum":["first","before","after","last"]},"target":{"type":"string","minLength":0,"maxLength":64},"instrument":{"type":"string","enum":["none","reasonable","octet"]}}),
                ),
                (
                    "console.freeze",
                    "Freeze one audio track over the session range up to its first active send or connected sidechain. Undo reuses the rendered file. Disable to recover the original playlist and processor state. Read frozen on the strip and its rendered slots via console.snapshot. Requires stopped transport.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.active",
                    "Activate or deactivate one track or bus while stopped, retaining clips and connections. Does not implicitly change other group members.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "console.remove_tracks",
                    "Remove selected ungrouped tracks or buses from this working session while stopped, retaining media and unused playlists. Reversible as a single edit. External devices must be disconnected.",
                    json!({"tracks":{"type":"array","items":id,"minItems":1,"maxItems":16,"uniqueItems":true}}),
                ),
                (
                    "console.duplicate",
                    "Duplicate tracks and buses with their processing, independent copied or new playlists and internal main-port routing. No device connections. At most sixteen new strips per operation, stopped transport.",
                    json!({"tracks":{"type":"array","items":id,"minItems":1,"maxItems":16,"uniqueItems":true},"playlist":{"type":"string","enum":["copy","new"]},"count":int(1,16),"at":{"type":"string","enum":["first","before","after","last"]}}),
                ),
                (
                    "console.playlists",
                    "Change selected track playlists together while stopped. For new/copy supply name. For use supply the common group ID, first selects each earliest playlist. Leave unused strings empty.",
                    json!({"tracks":lanes,"mode":{"type":"string","enum":["new","copy","first","use"]},"name":{"type":"string","minLength":0,"maxLength":128},"group":{"type":"string","minLength":0,"maxLength":128}}),
                ),
                (
                    "console.playlist",
                    "Change a track playlist while stopped. For use pass the target ID, otherwise the active ID. Name is empty for use and clear. Clear keeps the source files.",
                    json!({"route":id,"playlist":id,"mode":{"type":"string","enum":["use","new","copy","rename","clear"]},"name":{"type":"string","minLength":0,"maxLength":128}}),
                ),
                (
                    "console.group",
                    "Create (empty group ID) or update a native route group. Supply the entire membership and link settings. Stop before changing membership. Master, VCA groups and subgroups are protected.",
                    json!({"group":{"type":"string","minLength":0,"maxLength":64},"name":{"type":"string","minLength":1,"maxLength":128},"tracks":lanes,"rgb":int(0,16777215),"active":{"type":"boolean"},"gain":{"type":"boolean"},"relative":{"type":"boolean"},"mute":{"type":"boolean"},"solo":{"type":"boolean"},"select":{"type":"boolean"},"color":{"type":"boolean"}}),
                ),
                (
                    "console.ungroup",
                    "Remove a native route group without deleting tracks or changing their values.",
                    json!({"group":id}),
                ),
                (
                    "console.reorder",
                    "Move tracks and buses as a block before/after target, or one row up/down with empty target. Master is pinned. One undo, no change to patching.",
                    json!({"tracks":lanes,"mode":{"type":"string","enum":["before","after","up","down"]},"target":{"type":"string","minLength":0,"maxLength":64}}),
                ),
                (
                    "console.color",
                    "Set the native strip color as 24-bit RGB.",
                    json!({"route":id,"rgb":int(0,16777215)}),
                ),
                (
                    "console.comment",
                    "Replace the native strip comment. Use an empty string to clear.",
                    json!({"route":id,"text":{"type":"string","minLength":0,"maxLength":16384}}),
                ),
                (
                    "console.rename",
                    "Rename a track or bus on the stopped working copy.",
                    json!({"route":id,"name":{"type":"string","minLength":1,"maxLength":128}}),
                ),
                (
                    "console.move",
                    "Swap an effect with the previous (before=true) or next compatible effect or fader while stopped.",
                    json!({"route":id,"slot":id,"before":{"type":"boolean"}}),
                ),
                (
                    "video.snapshot",
                    "Read the bound picture and sound edit list in audio samples and FilmCraft ticks.",
                    json!({}),
                ),
                (
                    "video.step",
                    "Move to the next or previous picture frame while stopped.",
                    json!({"forward":{"type":"boolean"}}),
                ),
                (
                    "video.edit",
                    "Edit the linked clip at the stopped playhead and save the working copy. Undo/redo use video history.",
                    json!({"edit":{"type":"string","enum":["split","in","out","left","right","remove","undo","redo"]}}),
                ),
                (
                    "workspace.status",
                    "Read the current layout and view state.",
                    json!({}),
                ),
                (
                    "workspace.review",
                    "Read one local review snapshot: project revision, transport and visible cursor, selection, active and selected cue bounds, montage frame and source ticks. No media or edits.",
                    json!({}),
                ),
                (
                    "workspace.metering",
                    "Store profile defaults for new tracks, buses and masters and update metering. Hold is in ms. Falloff in tenths of dB per second, zero until reset. Line-up and DIN in dBFS, VU in dBu, alert threshold in tenths of dBFS. Undo with workspace history. Read workspace.status.metering.",
                    json!({"hold_ms":{"type":"integer","enum":[0,1600,4000,8000]},"falloff_tenths":{"type":"integer","enum":[0,66,86,120,133,200,320]},"lineup":{"type":"integer","enum":[-24,-20,-18,-15]},"din":{"type":"integer","enum":[-24,-20,-18,-15]},"vu":{"type":"integer","enum":[-2,0,4,8]},"threshold_tenths":int(-100,0),"master":meter,"track":meter,"bus":meter}),
                ),
                (
                    "workspace.loudness_view",
                    "Open or close selection loudness report. Refresh to read the stopped selection. Choose zero-based tab and waveform modes. Read workspace.status.loudness_view for metrics.",
                    json!({"visible":{"type":"boolean"},"refresh":{"type":"boolean"},"tab":int(0,7),"logarithmic":{"type":"boolean"},"rectified":{"type":"boolean"}}),
                ),
                (
                    "workspace.spectral_view",
                    "Show or hide selection analysis. Refresh reads the current selection on the stopped transport. Enable fitted dB scale, min/max bands and proportional weighting. hidden lists zero-based rows. Read workspace.status.spectral_view.",
                    json!({"visible":{"type":"boolean"},"refresh":{"type":"boolean"},"fit":{"type":"boolean"},"bands":{"type":"boolean"},"pink":{"type":"boolean"},"hidden":{"type":"array","maxItems":8,"uniqueItems":true,"items":int(0,7)}}),
                ),
                (
                    "workspace.rta",
                    "Configure the floating analyzer. The stereo master is included automatically. routes specifies up to seven additional audio strips. Pause freezes the view. No new audio connections, history or track edits.",
                    json!({"visible":{"type":"boolean"},"pause":{"type":"boolean"},"routes":{"type":"array","maxItems":7,"uniqueItems":true,"items":id},"speed":{"type":"string","enum":["rapid","fast","moderate","slow","noise"]},"warp":{"type":"string","enum":["bark","medium","high"]}}),
                ),
                (
                    "workspace.rta_frame",
                    "Read the most recent perceptual spectrum, at frequencies hz. tenths maps route IDs to pink-weighted tenths of a decibel. Not a calibrated level meter.",
                    json!({}),
                ),
                (
                    "workspace.keyboard",
                    "Configure the floating virtual keyboard, in this window only. Channel 1..16, central octave -1..7, span 2..11, keyboard velocity 1..127 and transpose -12..12. Does not connect or monitor a track.",
                    json!({"visible":{"type":"boolean"},"channel":int(1,16),"octave":int(-1,7),"span":int(2,11),"velocity":int(1,127),"transpose":int(-12,12)}),
                ),
                (
                    "workspace.key",
                    "Play one untransposed MIDI note on the open virtual keyboard, or release with velocity 0. Transpose applies at NoteOn. No recording or session edit.",
                    json!({"note":int(0,127),"velocity":int(0,127)}),
                ),
                (
                    "workspace.key_control",
                    "Set a controller 0..127 to value 0..127, or send pitch bend with controller 128 and value 0..16383 (8192 center). Requires an open keyboard.",
                    json!({"controller":int(0,128),"value":int(0,16383)}),
                ),
                (
                    "workspace.key_panic",
                    "Release all virtual keys, cancel sustain, stop notes and reset controllers on the virtual keyboard channel.",
                    json!({}),
                ),
                (
                    "workspace.step_entry",
                    "At rest in F8, configure step entry for the current clip's first MIDI input. Tick is clip relative. To rest, tie the previous step, advance to the next bar or stop, repeat the current settings from workspace.status.piano.step_entry. Chords commit on the final release. No transport recording.",
                    json!({"clip":id,"action":{"type":"string","enum":["configure","rest","tie","bar","stop"]},"tick":int(0,1_000_000_000),"denominator":{"type":"integer","enum":[1,2,4,8,16,32,64]},"shape":{"type":"string","enum":["straight","dotted","triplet"]},"chord":{"type":"boolean"}}),
                ),
                (
                    "workspace.piano_selection",
                    "Select exact note rows in the current piano roll clip, without changing MIDI. An empty list clears selection. Open the pitch and rhythm inspector with tools.",
                    json!({"clip":id,"notes":chord(0),"tools":{"type":"boolean"}}),
                ),
                (
                    "workspace.midi_log",
                    "Trace a native channel MIDI port, or the virtual keyboard when route is empty. Channel selects the zero-based port. Choose decimal data, delta sample times, enabled, follow, capacity (20..2000).",
                    json!({"visible":{"type":"boolean"},"route":{"type":"string","minLength":0,"maxLength":64},"input":{"type":"boolean"},"channel":int(0,255),"delta":{"type":"boolean"},"decimal":{"type":"boolean"},"enabled":{"type":"boolean"},"follow":{"type":"boolean"},"lines":int(20,2000)}),
                ),
                (
                    "workspace.midi_view",
                    "Filter the open MIDI tracer display only. -1 shows all channels. Channel indices 0..15 select channel events only. SysEx and system require -1. Recording, playback and midi_events stay unfiltered.",
                    json!({"kind":{"type":"string","enum":["all","notes","cc","pressure","pitch","program","sysex","system"]},"channel":int(-1,15)}),
                ),
                (
                    "workspace.midi_events",
                    "Read the open MIDI tracer, oldest first. Each row has engine sample stamp, complete byte count and up to 256 leading bytes (16 on older hosts). Overflow counters are separate from history trimming.",
                    json!({}),
                ),
                (
                    "workspace.midi_clear",
                    "Clear the trace view without affecting the selected port or session.",
                    json!({}),
                ),
                (
                    "workspace.recorder",
                    "Select an input by zero-based index to filter connected tracks, or all tracks with index 0. Compact view hides the input history. The recorder must be open.",
                    json!({"filter":{"type":"string","enum":["all","audio","midi"]},"index":int(0,255),"compact":{"type":"boolean"},"journal":{"type":"boolean"}}),
                ),
                (
                    "workspace.input_levels",
                    "Read the recorder's latest displayed input meters and connection counts on the open Recorder page. Ports are numbered by device order without exposing names or samples. No microphone or port connection is created.",
                    json!({}),
                ),
                (
                    "workspace.reset_inputs",
                    "Reset the native input meter peak holds on the open Recorder page. Preserves routing and recording state.",
                    json!({}),
                ),
                (
                    "workspace.plugin_response",
                    "Expand frequency analysis in one audio insert's generic controls, or collapse the active one. Signal choices include the output/input ratio. A test impulse reaches an isolated clone only. Live input and output spectra pause during recording and export.",
                    json!({"route":id,"slot":id,"visible":{"type":"boolean"},"phase":{"type":"boolean"},"range_db":{"type":"integer","enum":[6,12,15,24,36,64]},"signal":{"type":"string","enum":["off","ratio","input","output","input40","output40"]}}),
                ),
                (
                    "workspace.response_frame",
                    "Read the last displayed analysis for that insert. Impulse points [Hz,dB,degrees], live points [Hz,input dB,output dB]. Columns use Ardour logarithmic spacing with 1 kHz at center. No audio samples.",
                    json!({"route":id,"slot":id}),
                ),
                (
                    "workspace.plugin_load",
                    "Display the native per-insert DSP timing panel and choose route order, peak or mean ascending. The meter pauses during recording and offline export.",
                    json!({"visible":{"type":"boolean"},"sort":{"type":"string","enum":["route","peak","mean"]}}),
                ),
                (
                    "workspace.load_frame",
                    "Read the most recent complete per-insert measurement while open, with cycle length and min/max/mean/standard deviation in microseconds. Null indicates insufficient observations.",
                    json!({}),
                ),
                (
                    "workspace.reset_load",
                    "Clear timing counters for one insert by ID, or all if slot is empty. Requires the open load panel. No change to session history.",
                    json!({"slot":{"type":"string","minLength":0,"maxLength":64}}),
                ),
                (
                    "workspace.big_clock",
                    "Choose the independent floating clock format. Read the displayed text via workspace.status.windows.clock when open.",
                    json!({"mode":{"type":"string","enum":["bbt","timecode","minutes","seconds","samples"]}}),
                ),
                (
                    "workspace.dialog",
                    "Show or dismiss a specific live editor dialog. Does not submit changes, open a project, start an installer or cancel a running export. Read workspace.status.dialog. Visibility is transient.",
                    json!({"name":{"type":"string","enum":["new_session","open_session","recent","snapshot","preferences","session_settings","add_tracks","import","export","windows_vst","review"]},"visible":{"type":"boolean"}}),
                ),
                (
                    "workspace.window",
                    "Show or hide a floating window. See workspace.status.windows for actual visibility and pending state. Does not change the transport.",
                    json!({"name":{"type":"string","enum":["clock","transport","locations"]},"visible":{"type":"boolean"}}),
                ),
                (
                    "workspace.meterbridge",
                    "Show or hide the floating native meter bridge. Read actual visibility and pending state via workspace.status.meterbridge. Does not connect any input or arm a track.",
                    json!({"visible":{"type":"boolean"}}),
                ),
                (
                    "workspace.show",
                    "Switch a workspace without moving the transport.",
                    json!({"page":{"type":"string","enum":["editor","mixer","split","recorder","cues","piano"]}}),
                ),
                (
                    "workspace.panel",
                    "Show or hide a workspace panel. tab_* controls header visibility only. bottom_mixer opens the editor with a mixer below it. fit_chain fits embedded editors to the available width.",
                    json!({"panel":{"type":"string","enum":["strip","routes","devices","fit_chain","tab_editor","tab_mixer","tab_recorder","tab_cues","tab_piano","classic_header","bottom_mixer","video","regions","ruler","dialogue","cue_tools","clip_tools","selection_tips","summary","vertical_summary","master","heights","minutes","timecode","positions","ranges","samples","beats","tempo","sections","cd_marks","cue_marks"]},"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.layers",
                    "Display the active audio playlist as stacked layers or overlaid regions without changing playback.",
                    json!({"route":id,"mode":{"type":"string","enum":["stacked","overlaid"]}}),
                ),
                (
                    "workspace.lane",
                    "Set track height (0 for default or 26-768 logical px), mixer strip width mode and visibility.",
                    json!({"route":id,"height":int(0,768),"narrow":{"type":"boolean"},"visible":{"type":"boolean"}}),
                ),
                (
                    "workspace.fx_waves",
                    "Display the rendered output of short audio regions with Region FX when idle. Does not change the session or its sound.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.wave_style",
                    "Set rectified magnitude or bipolar waveform, zero line and whether to show processed levels. Display only.",
                    json!({"rectified":{"type":"boolean"},"zero":{"type":"boolean"},"processed":{"type":"boolean"}}),
                ),
                (
                    "workspace.waveform",
                    "Set display gain (1, 2, 4 or 8), log scale, RMS and horizontal zoom (2 to this power). No audio changes.",
                    json!({"gain":int(1,8),"log":{"type":"boolean"},"rms":{"type":"boolean"},"zoom_power":int(0,30)}),
                ),
                (
                    "workspace.nudge",
                    "Choose the time nudge in exact samples, zero for the five-second default. The display unit never rounds the stored duration.",
                    json!({"samples":int(0,4294967295),"unit":{"type":"string","enum":["timecode","samples","milliseconds","seconds","frames"]}}),
                ),
                (
                    "workspace.grid",
                    "Select grid and magnetic snapping. Musical divisions need a constant tempo and meter.",
                    json!({"grid":{"type":"string","enum":["bar","quarter","eighth","sixteenth","thirtysecond","triplet","second","tenth","frame","sample","edges","marks"]},"snap":{"type":"boolean"}}),
                ),
                (
                    "workspace.theme",
                    "Choose the workspace color scheme. Read workspace.status.layout.theme. Undo with workspace.history.",
                    json!({"theme":{"type":"string","enum":["graphite","cinema","studio","focus"]}}),
                ),
                (
                    "workspace.clock",
                    "Set the display of one of the two transport clocks.",
                    json!({"secondary":{"type":"boolean"},"mode":{"type":"string","enum":["bbt","timecode","minutes","seconds","samples"]}}),
                ),
                (
                    "workspace.editor_view",
                    "Store, recall or clear an editor view in this session. Slots are 1 through 12. Does not move the playhead.",
                    json!({"slot":{"type":"integer","minimum":1,"maximum":12},"action":{"type":"string","enum":["save","recall","clear"]}}),
                ),
                (
                    "workspace.summary_height",
                    "Set preferred height of the editor summary in logical pixels, clamped to available space. 21 restores the minimum.",
                    json!({"height":int(21,240)}),
                ),
                (
                    "workspace.foldback_view",
                    "Select a foldback bus and show or hide its sends on the mixer faders. This changes neither signal routing nor send levels.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.mini_timeline",
                    "Choose the time span in seconds for the transport navigation timeline. Does not seek or change editor zoom.",
                    json!({"seconds":{"type":"integer","enum":[30,60,120,300,600,1200]}}),
                ),
                (
                    "workspace.zoom_focus",
                    "Choose the fixed point for horizontal zoom in the editor. Mouse falls back to the middle outside the timeline.",
                    json!({"mode":{"type":"string","enum":["left","right","center","playhead","mouse","edit"]}}),
                ),
                (
                    "workspace.navigate",
                    "Zoom, restore the previous zoom and its position, or pan the editor by a page without moving transport.",
                    json!({"action":{"type":"string","enum":["in","out","all","selection","toggle","up","down","forward","back","screen_forward","screen_back"]}}),
                ),
                (
                    "workspace.resolution",
                    "Set base timeline samples per physical pixel, or zero to fit the session. Reset horizontal zoom.",
                    json!({"samples":int(0,1048576)}),
                ),
                (
                    "workspace.follow",
                    "Follow mode. Reduced motion uses instant jumps.",
                    json!({"mode":{"type":"string","enum":["off","page","smooth","fixed"]},"reduced":{"type":"boolean"}}),
                ),
                (
                    "transport.record_mode",
                    "Select layered, sound-on-sound or replacement recording in the working copy. Replace requires one MIDI track without loop recording. Does not engage recording.",
                    json!({"mode":{"type":"string","enum":["layered","sound_on_sound","replace"]}}),
                ),
                (
                    "console.record_safe",
                    "Set native Record Safe on an audio or MIDI track. Requires stopped transport.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.record_lead",
                    "Choose pre-roll before local playback or recording. Half a second, one, two or five seconds, one or two bars. Does not start transport.",
                    json!({"lead":{"type":"string","enum":["half","one","two","five","bar","bars"]}}),
                ),
                (
                    "workspace.record_target",
                    "Choose a mono audio track, a fully patched 2–8 input audio track or a connected MIDI track for the next local take, or an empty string for a new audio track. No access to recording, monitoring, ports or microphone.",
                    json!({"route":{"type":"string","minLength":0,"maxLength":64}}),
                ),
                (
                    "workspace.record_targets",
                    "Choose destinations for one local take. Multiple tracks require existing connections, at most eight audio channels plus one MIDI track. Empty list clears selection. Does not connect ports or start recording.",
                    json!({"tracks":{"type":"array","items":id,"minItems":0,"maxItems":9,"uniqueItems":true}}),
                ),
                (
                    "workspace.automation",
                    "Display all or only existing mixer and plugin lanes on a route, or hide them, in one view-history step.",
                    json!({"route":id,"mode":{"type":"string","enum":["existing","all","hide"]}}),
                ),
                (
                    "workspace.fx_height",
                    "Set automation lane height in logical pixels (53–768). Double click the resize grip to reset.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"height":int(53,768)}),
                ),
                (
                    "workspace.fx_lane",
                    "Show or hide a parameter automation lane below its track or bus. Requires an automatable parameter.",
                    json!({"route":id,"slot":id,"index":int(0,65535),"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.touch_knob",
                    "Remember a touched control without editing its value. When follow is enabled replace the one temporary automation lane. Pinned lanes stay visible.",
                    json!({"route":id,"slot":id,"index":int(0,65535)}),
                ),
                (
                    "workspace.pin_edited",
                    "Keep auto-shown lanes open when their points have been edited.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.follow_knob",
                    "Reveal automation when changing a plug-in, pan, trim, mute, width or send control.",
                    json!({"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.midi_connections",
                    "Inspect the MIDI connections matrix at a zero-based cell. Does not connect anything. Use console.midi_patch to change internal MIDI links.",
                    json!({"enabled":{"type":"boolean"},"sources":{"type":"string","enum":["tracks","buses","devices","apps"]},
                        "targets":{"type":"string","enum":["tracks","buses","devices","apps"]},
                        "row":int(0,65535),"column":int(0,65535)}),
                ),
                (
                    "workspace.connections",
                    "Inspect the audio connections matrix at a zero-based cell. Does not connect anything. Use console.patch to edit internal audio links.",
                    json!({"enabled":{"type":"boolean"},"sources":{"type":"string","enum":["tracks","buses","devices","apps"]},
                        "targets":{"type":"string","enum":["tracks","buses","devices","apps"]},
                        "row":int(0,65535),"column":int(0,65535)}),
                ),
                (
                    "workspace.track_layout",
                    "Fit, hide or adjust heights of selected lanes. Fit uses the current editor viewport. Undo via workspace.history.",
                    json!({"mode":{"type":"string","enum":["hide","grow","shrink","fit","reset"]}}),
                ),
                (
                    "workspace.find_route",
                    "Find tracks and buses by name in the editor. Search opens case-insensitive matches in workspace.status.finder, reveal shows a zero-based result without changing selection or transport. Cancel closes this dialog. Undo hidden-lane visibility via workspace.history.",
                    json!({"query":{"type":"string","minLength":0,"maxLength":128},"row":int(0,65535),"action":{"type":"string","enum":["search","reveal","cancel"]}}),
                ),
                (
                    "workspace.bindings",
                    "List global keyboard actions with current and default keys. Local recording shortcuts can only be changed at the keyboard.",
                    json!({}),
                ),
                (
                    "workspace.bind",
                    "Set one shortcut by action ID from workspace.bindings. Use a vacant shortcut, F12, Shift+F1..F12 or a free Ctrl+Alt+letter. Empty unbinds, default restores. Undo via workspace.history.",
                    json!({"id":{"type":"string","minLength":1,"maxLength":48},"key":{"type":"string","minLength":0,"maxLength":40}}),
                ),
                (
                    "workspace.inline_controls",
                    "Choose the inline display and visible input controls of one mixer insert, in plug-in order. Empty ports hides all controls. Undo via workspace.history.",
                    json!({"route":id,"slot":id,"display":{"type":"boolean"},"ports":{"type":"array","minItems":0,"maxItems":512,"uniqueItems":true,"items":int(0,65535)}}),
                ),
                (
                    "workspace.editor_mode",
                    "Choose the preferred editor for future double clicks. Empty URI sets the global native or generic preference. Mode default clears a bundled plug-in override. Undo with workspace.history.",
                    json!({"uri":{"type":"string","minLength":0,"maxLength":256},"mode":{"type":"string","enum":["default","native","generic"]}}),
                ),
                (
                    "workspace.embedded_chain",
                    "Expand supported insert editors for a channel or collapse its embedded views. Detached windows remain open on collapse. Read workspace.status.plugin_host.editors. Reverse with enabled or individual editor commands.",
                    json!({"route":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.plugin_keyboard",
                    "Give a GPUI insert editor keyboard input while focused. False restores DAW shortcuts (default). Read workspace.status.plugin_host.editors[].plugin_keyboard. Does not send keys.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.embedded_editor",
                    "Display the live native editor in the channel chain. Read workspace.status.plugin_host. Closing the editor keeps the insert.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.native_editor",
                    "Open, raise or close the plugin editor for this existing insert. Each insert has an independent surface. See workspace.status.plugin_host.editors. Read workspace.status.plugin_host and native_editors.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.plugin",
                    "Show, raise or close this instance's generic plugin editor and filter its controls. An empty query shows all. Read workspace.status.plugins in stacking order, plugin is in front. Eight windows total including native editors.",
                    json!({"route":id,"slot":id,"enabled":{"type":"boolean"},"query":{"type":"string","minLength":0,"maxLength":80}}),
                ),
                (
                    "workspace.plugin_manager",
                    "Show or close the plugin manager. List matching URIs, window support and usage in workspace.status.plugin_manager. Empty query matches all.",
                    json!({"enabled":{"type":"boolean"},"query":{"type":"string","minLength":0,"maxLength":96},"filter":{"type":"string","enum":["all","favorites","hidden","used","native","generic","sidechain"]}}),
                ),
                (
                    "workspace.hidden_plugin",
                    "Hide or show a bundled effect in the track and region pickers. Hiding clears favorite status and leaves existing inserts untouched. Undo via workspace.history.",
                    json!({"uri":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.favorite",
                    "Show or hide a URI from console.snapshot.effects in mixer favorites. Favoriting also unhides it. Undo with workspace.history.",
                    json!({"uri":id,"enabled":{"type":"boolean"}}),
                ),
                (
                    "workspace.edit_point",
                    "Choose the edit point for split, sync and fades. Mouse falls back to the playhead outside the lane area.",
                    json!({"source":{"type":"string","enum":["mouse","playhead"]}}),
                ),
                (
                    "workspace.keymap",
                    "Choose Ardour editing keys (default) or the earlier DAW Lab shortcuts.",
                    json!({"profile":{"type":"string","enum":["ardour","lab"]}}),
                ),
                (
                    "workspace.edit_mode",
                    "Slide or lock region drags. Ripple, ripple_audio and interview affect range cut/deletion and pasting.",
                    json!({"mode":{"type":"string","enum":["slide","lock","ripple","ripple_audio","interview"]}}),
                ),
                (
                    "workspace.tool",
                    "Choose a timeline tool. Smart selects time above and moves objects below.",
                    json!({"mode":{"type":"string","enum":["object","smart","range","draw","cut","stretch"]}}),
                ),
                (
                    "workspace.select_xrun",
                    "Select visible regions at the next or previous saved capture discontinuity, wrapping at session ends. Returns frame and regions. Does not move the playhead.",
                    json!({"forward":{"type":"boolean"}}),
                ),
                (
                    "workspace.select_objects",
                    "Select explicit visible audio regions in object mode. The last ID receives focus.",
                    json!({"regions":lanes}),
                ),
                (
                    "workspace.select_ranges",
                    "Select intervals on visible lanes. Ranges are pairs of sample positions. Overlaps merge.",
                    json!({"tracks":lanes,"ranges":spans}),
                ),
                (
                    "workspace.browser",
                    "Show one editor list and filter by name, tags or track. Use workspace.panel to hide the list. Order=default restores the native sort.",
                    json!({"page":{"type":"string","enum":["tracks","sources","regions","groups","markers"]},"query":{"type":"string","minLength":0,"maxLength":128},"order":{"type":"string","enum":["default","name","channels","position","length","tags","effects"]},"descending":{"type":"boolean"}}),
                ),
                (
                    "workspace.selection_history",
                    "Undo or redo a selection change independently of edits and layout.",
                    json!({"redo":{"type":"boolean"}}),
                ),
                (
                    "workspace.selection_action",
                    "Change selected lanes or clear the current selection.",
                    json!({"action":{"type":"string","enum":["all","invert","clear"]}}),
                ),
                (
                    "workspace.range",
                    "Select a lane interval, in absolute session samples. Equal boundaries clear it.",
                    json!({"route":id,"start":frame,"end":frame}),
                ),
                (
                    "workspace.select",
                    "Select a strip by route id.",
                    json!({"route":id}),
                ),
                (
                    "workspace.reset",
                    "Restore the initial editor view and panel sizes.",
                    json!({}),
                ),
                (
                    "workspace.history",
                    "Undo a layout change or redo it. Independent of audio edits.",
                    json!({"redo":{"type":"boolean"}}),
                ),
                (
                    "mixer.mute",
                    "Set a single track's own mute in the live copy with the transport stopped.",
                    json!({"track":{"type":"string","minLength":1,"maxLength":64},"muted":{"type":"boolean"}}),
                ),
                (
                    "cue.inbox",
                    "List regular SRT, ASS and SSA files from the active session's Import directory.",
                    json!({}),
                ),
                (
                    "cue.import",
                    "Embed a subtitle file from cue.inbox, replacing the current text and role rules in the working copy. Stopped only. Undo via edit.undo.",
                    json!({"file":{"type":"string","minLength":1,"maxLength":256}}),
                ),
                (
                    "review.list",
                    "List up to 16 local review notes with their stable IDs, unresolved count, session revision and optimistic token. Intervals are fixed absolute, half-open sample ranges.",
                    json!({"first":int(0,512)}),
                ),
                (
                    "review.add",
                    "Add a project note. Use a fresh token from review.list or workspace.review.review_token. Supply a track ID or project, and the exact selection in samples. Set track=project and start=end=0 for text only. Stopped. Undo via edit.undo.",
                    json!({"token":{"type":"string","minLength":64,"maxLength":64},"track":id,"start":frame,"end":frame,"text":{"type":"string","minLength":1,"maxLength":768}}),
                ),
                (
                    "review.take",
                    "Add a note to source samples in one audio region. Use a fresh review.list token, region ID and an absolute nonempty session range [start,end) inside it. Follows source samples through moves and trims. No changes to the recording. Stopped. Undo via edit.undo.",
                    json!({"token":{"type":"string","minLength":64,"maxLength":64},"region":id,"start":frame,"end":frame,"text":{"type":"string","minLength":1,"maxLength":768}}),
                ),
                (
                    "review.cue",
                    "Add a note to one embedded subtitle. Use token from review.list, index and cue_token from cue.list (item.token). Follows inline text replacements and updated offsets. Stopped. Undo via edit.undo.",
                    json!({"token":{"type":"string","minLength":64,"maxLength":64},"index":int(0,99999),"cue_token":{"type":"string","minLength":64,"maxLength":64},"text":{"type":"string","minLength":1,"maxLength":768}}),
                ),
                (
                    "review.frame",
                    "Add a local note to the stopped linked montage. Use workspace.review.review_token and picture.frame (zero-based program frame, not samples). Supply area [left,top,right,bottom] in millionths from the top left or [0,0,1000000,1000000] for the full picture. Follows an unambiguous source position. Undo via edit.undo.",
                    json!({"token":{"type":"string","minLength":64,"maxLength":64},"frame":frame,"area":{"type":"array","minItems":4,"maxItems":4,"items":int(0,1000000)},"text":{"type":"string","minLength":1,"maxLength":768}}),
                ),
                (
                    "review.copy_frame",
                    "Read one open picture note as an opaque local packet for another cut of the same original. No paths, pixels or system clipboard access.",
                    json!({"id":{"type":"string","minLength":32,"maxLength":32}}),
                ),
                (
                    "review.preview_frame",
                    "Check a review.copy_frame packet in this linked cut. Returns the local position, note and token. No mutation. Rejects repeated, cropped or missing pictures.",
                    json!({"packet":{"type":"string","minLength":1,"maxLength":4096}}),
                ),
                (
                    "review.paste_frame",
                    "Attach one open picture note in this stopped cut. Confirm the same packet, token and position.frame from review.preview_frame. Retains the shared ID, statuses remain local. Undo via edit.undo.",
                    json!({"packet":{"type":"string","minLength":1,"maxLength":4096},"frame":frame,"token":{"type":"string","minLength":64,"maxLength":64}}),
                ),
                (
                    "review.resolve",
                    "Resolve or reopen one existing note at the revision returned by review.list. No media edits. Stopped. Undo via edit.undo.",
                    json!({"token":{"type":"string","minLength":64,"maxLength":64},"id":{"type":"string","minLength":32,"maxLength":32},"resolved":{"type":"boolean"}}),
                ),
                (
                    "cue.replace_text",
                    "Replace plain text for one embedded subtitle. Use the index and fresh token from cue.list. One string per line. Preserve timing, actor and formatting. Stopped only. Undo via edit.undo.",
                    json!({"index":int(0,99999),"token":{"type":"string","minLength":64,"maxLength":64},"lines":{"type":"array","minItems":1,"maxItems":64,"items":{"type":"string","maxLength":4096}}}),
                ),
                (
                    "cue.configure",
                    "Update a role filter for project or an audio track and select that scope. Regex matches actor names, empty with auto matches the track when possible. Signed offset and lead in milliseconds. Undo via edit.undo.",
                    json!({"track":id,"pattern":{"type":"string","minLength":0,"maxLength":4096},"auto":{"type":"boolean"},"visible":{"type":"boolean"},"lead":int(0,30000),"offset":int(-86400000,86400000)}),
                ),
                (
                    "cue.list",
                    "Read up to 32 dialogue lines from a zero-based index in the current scope.",
                    json!({"first":{"type":"integer","minimum":0,"maximum":100000}}),
                ),
                (
                    "cue.segment",
                    "Listen to one cue (context includes scope lead-in and tail_ms) or set exact loop or punch boundaries. Does not enable punch or arm any track.",
                    json!({"index":int(0,99999),"action":{"type":"string","enum":["listen","context","loop","punch"]},"tail_ms":int(0,30000)}),
                ),
                (
                    "workspace.time_selection",
                    "Select only timeline time, without tracks, equivalent to dragging the ruler triangles. Read selection.timeline. Undo via workspace.selection_history.",
                    json!({"start":int(0,9007199254740991),"end":int(1,9007199254740991)}),
                ),
                (
                    "workspace.cue_select",
                    "Select time ranges of consecutive cues in the filtered list on the scoped audio track or selected audio track for project scope. Zero-based. Undo with workspace.selection_history.",
                    json!({"first":int(0,99999),"count":int(1,128)}),
                ),
                (
                    "workspace.cue_tail",
                    "Post-roll after a cue in context audition from the GUI in milliseconds. Undo with workspace.history.",
                    json!({"ms":int(0,30000)}),
                ),
                (
                    "cue.go",
                    "Locate a zero-based dialogue line with lead-in. Session Auto Play may start playback.",
                    json!({"index":{"type":"integer","minimum":0,"maximum":99999}}),
                ),
                (
                    "cue.lead",
                    "Change lead-in for the current scope in this live view.",
                    json!({"ms":{"type":"integer","minimum":0,"maximum":30000}}),
                ),
                (
                    "cue.visible",
                    "Toggle dialogue placeholders in this view.",
                    json!({"visible":{"type":"boolean"}}),
                ),
                (
                    "cue.scope",
                    "Choose track ID or project. Reset the live lead-in to that scope's default.",
                    json!({"track":{"type":"string","minLength":1,"maxLength":64}}),
                ),
            ] {
                list.push(Tool {
                    name,
                    description,
                    fields,
                    read_only: matches!(
                        name,
                        "cue.list"
                            | "review.list"
                            | "review.copy_frame"
                            | "review.preview_frame"
                            | "cue.inbox"
                            | "workspace.rta_frame"
                            | "workspace.response_frame"
                            | "workspace.bindings"
                            | "music.snapshot"
                            | "music.source"
                            | "music.midnam"
                            | "session.recent"
                            | "session.versions"
                            | "export.analysis"
                            | "console.presets"
                            | "console.snapshot"
                            | "clip.snapshot"
                            | "clip.inbox"
                            | "clip.sources"
                            | "clip.spectrum"
                            | "clip.loudness"
                            | "clip.find_silence"
                            | "clip.find_onsets"
                            | "clip.inspect"
                            | "clip.fx_list"
                            | "clip.next_transient"
                            | "automation.snapshot"
                            | "workspace.status"
                            | "workspace.review"
                            | "video.snapshot"
                    ),
                });
            }
            list.push(Tool{name:"mixer.gain",description:"Set a track fader in the live copy. Linear coefficient, 1 is unity.",fields:json!({"track":{"type":"string","minLength":1,"maxLength":64},"gain":{"type":"number","minimum":0,"maximum":16}}),read_only:false});
            list.push(Tool {
                name: "session.save",
                description: "Save the live working copy. Recording stays local to the GUI.",
                fields: json!({}),
                read_only: false,
            });
        }
        if let Surface::Ardour = self {
            list.retain(|t| {
                matches!(
                    t.name,
                    "edit.undo"
                        | "edit.redo"
                        | "session.regions"
                        | "session.status"
                        | "region.select"
                        | "region.gain"
                        | "transport.play"
                        | "transport.seek"
                )
            });
            for tool in &mut list {
                if tool.name == "region.gain" {
                    tool.description =
                        "Adjust the selected audio region in dB. No changes to the original file.";
                }
            }
            list.push(Tool {
                name: "region.nudge",
                description: "Move the selected audio region by signed milliseconds.",
                fields: json!({"ms":{"type":"integer","minimum":-60000,"maximum":60000}}),
                read_only: false,
            });
            list.push(Tool {
                name: "region.mute",
                description: "Set mute on the selected audio region.",
                fields: json!({"muted":{"type":"boolean"}}),
                read_only: false,
            });
        }
        list
    }
}

use serde_json::{Value, json};

struct Tool {
    name: &'static str,
    description: &'static str,
    fields: Value,
    read_only: bool,
}

impl Tool {
    fn schema(&self) -> Value {
        let keys: Vec<_> = self.fields.as_object().unwrap().keys().collect();
        json!({
            "name": self.name, "description": self.description,
            "inputSchema": {"type":"object","properties":self.fields,
                "required": keys,"additionalProperties": false},
            "annotations": {"readOnlyHint":self.read_only,"openWorldHint":false}
        })
    }

    fn validate(&self, args: &Value) -> Result<(), String> {
        let map = args.as_object().ok_or("Arguments must be an object")?;
        let specs = self.fields.as_object().unwrap();
        if map.keys().any(|k| !specs.contains_key(k)) {
            return Err("Unexpected argument. Check tools/list.".into());
        }
        for (field, spec) in specs {
            let value = map.get(field).ok_or_else(|| format!("Missing {field}"))?;
            if !Self::valid_field(spec, value) {
                return Err(format!("Invalid {field}. Expected {spec}"));
            }
        }
        Ok(())
    }

    fn valid_field(spec: &Value, value: &Value) -> bool {
        match spec["type"].as_str() {
            Some("array") => value.as_array().is_some_and(|items| {
                let n = items.len() as u64;
                if n < spec["minItems"].as_u64().unwrap_or(0)
                    || spec["maxItems"].as_u64().is_some_and(|max| n > max)
                {
                    return false;
                }
                let mut seen = std::collections::HashSet::new();
                items.iter().all(|item| {
                    Self::valid_field(&spec["items"], item)
                        && (spec["uniqueItems"] != true || seen.insert(item))
                })
            }),
            Some("boolean") => value.is_boolean(),
            Some("number") => value.as_f64().is_some_and(|x| {
                (spec["minimum"].as_f64().unwrap()..=spec["maximum"].as_f64().unwrap()).contains(&x)
            }),
            Some("integer") if spec["enum"].is_array() => {
                value.is_i64()
                    && spec["enum"]
                        .as_array()
                        .is_some_and(|options| options.contains(value))
            }
            Some("integer") if spec["minimum"] == 0 => value
                .as_u64()
                .is_some_and(|n| n <= spec["maximum"].as_u64().unwrap()),
            Some("integer") => value.as_i64().is_some_and(|n| {
                (spec["minimum"].as_i64().unwrap()..=spec["maximum"].as_i64().unwrap()).contains(&n)
            }),
            Some("string") if spec["enum"].is_array() => {
                spec["enum"].as_array().unwrap().contains(value)
            }
            Some("string") => value.as_str().is_some_and(|s| {
                ((s.is_empty() && spec["minLength"].as_u64() == Some(0)) || !s.trim().is_empty())
                    && !s.chars().any(char::is_control)
                    && spec["minLength"]
                        .as_u64()
                        .is_none_or(|min| s.chars().count() >= min as usize)
                    && spec["maxLength"]
                        .as_u64()
                        .is_some_and(|max| s.chars().count() <= max as usize)
            }),
            _ => false,
        }
    }
}

fn tools() -> Vec<Tool> {
    let read = |name, description| Tool {
        name,
        description,
        fields: json!({}),
        read_only: true,
    };
    let write = |name, description, fields| Tool {
        name,
        description,
        fields,
        read_only: false,
    };
    let enabled = json!({"enabled":{"type":"boolean"}});
    let delta = json!({"delta_db":{"type":"integer","minimum":-24,"maximum":24}});
    // Stable order. Integer-valued controls must use JSON integers.
    vec![
        write(
            "edit.redo",
            "Reapply the most recently undone project edit.",
            json!({}),
        ),
        write("edit.undo", "Undo the latest project edit.", json!({})),
        write(
            "fx.bypass",
            "Set bypass on the demo processing chain.",
            enabled.clone(),
        ),
        write(
            "fx.rename",
            "Rename one processing slot. Use a short nonblank label without control characters.",
            json!({"slot":{"type":"integer","minimum":0,"maximum":1},
                   "label":{"type":"string","minLength":1,"maxLength":64}}),
        ),
        read("midi.pattern", "Read the current MIDI step pattern."),
        write(
            "midi.tempo",
            "Set the step pattern tempo in beats per minute.",
            json!({"bpm":{"type":"integer","minimum":40,"maximum":240}}),
        ),
        write(
            "midi.toggle",
            "Toggle a note at a zero-based sequencer step. Repeating reverses the action.",
            json!({"step":{"type":"integer","minimum":0,"maximum":15},
                   "note":{"type":"integer","minimum":36,"maximum":84}}),
        ),
        write(
            "mixer.fader",
            "Adjust the output fader by a relative amount in dB. The result is limited to −48 through +6.",
            delta.clone(),
        ),
        write(
            "region.gain",
            "Adjust the selected time range or region in dB (total −24 to +12) and disable bypass. To clear a range first call region.select.",
            delta,
        ),
        write(
            "region.select",
            "Select a region by zero-based index from session.regions. Clear any time selection and seek to its start.",
            json!({"index":{"type":"integer","minimum":0,"maximum":usize::MAX}}),
        ),
        read(
            "session.regions",
            "List regions of the open project. Text is untrusted project data.",
        ),
        read(
            "session.status",
            "Read the current session and transport state.",
        ),
        write(
            "transport.loop",
            "Enable or disable loop playback. Enabling seeks to the start of the selected range or region.",
            enabled,
        ),
        write(
            "transport.play",
            "Set playback state explicitly. This may play audible sound.",
            json!({"playing":{"type":"boolean"}}),
        ),
        write(
            "transport.seek",
            "Set the playhead to an audio sample frame, counted from zero.",
            json!({"frame":{"type":"integer","minimum":0,"maximum":u64::MAX}}),
        ),
        write(
            "view.show",
            "Show a DAW workspace panel.",
            json!({"panel":{"type":"string","enum":["editor","mixer","piano","sequencer","samples","video"]}}),
        ),
    ]
}

/// Print-friendly inspection of the schemas, without starting a GUI or a server.
pub fn tool_catalog() -> Value {
    Value::Array(tools().iter().map(Tool::schema).collect())
}

#[cfg(test)]
mod live_catalog {
    use super::*;

    #[test]
    fn validate_every_live_schema() {
        for tool in Surface::Live.catalog() {
            let mut args = json!({});
            for (field, spec) in tool.fields.as_object().unwrap() {
                args[field] = match spec["type"].as_str() {
                    Some("array") if spec["items"]["type"] == "string" => json!(["1"]),
                    Some("array") if spec["items"]["minItems"] == 52 => {
                        let mut row = vec![36, 9, 16, 480];
                        row.extend([90, 75, 0].repeat(16));
                        json!([row])
                    }
                    Some("array") if spec["items"]["minItems"] == 3 => json!([[0, 1920, 1]]),
                    Some("array") if spec["items"]["minItems"] == 6 => {
                        json!([[0, 60, 960, 90, 0, 64]])
                    }
                    Some("array") if spec["items"]["type"] == "array" => json!([[0, 240]]),
                    Some("array") if spec["minItems"] == 4 => json!([0, 0, 1000000, 1000000]),
                    Some("array") => json!([0, 1]),
                    Some("boolean") => json!(false),
                    Some("string" | "integer") if spec["enum"].is_array() => {
                        spec["enum"][0].clone()
                    }
                    Some("number" | "integer") => {
                        assert!(spec["maximum"].is_number(), "{}.{field}", tool.name);
                        spec["minimum"].clone()
                    }
                    Some("string") => {
                        json!("x".repeat(spec["minLength"].as_u64().unwrap_or(1) as usize))
                    }
                    _ => panic!("{}.{field}", tool.name),
                };
            }
            tool.validate(&args)
                .unwrap_or_else(|e| panic!("{} {e}", tool.name));
        }
    }

    #[test]
    fn no_remote_arming_and_strict_live_values() {
        let tools = Surface::Live.catalog();
        assert_eq!(tools.len(), 411);
        let bits = json!({"type":"integer","enum":[16,24,32]});
        assert!(Tool::valid_field(&bits, &json!(24)));
        for invalid in [json!(17), json!("24"), json!(24.5)] {
            assert!(!Tool::valid_field(&bits, &invalid));
        }

        assert!(tools.iter().all(|t| !t.name.starts_with("take.")));
        let get = |name: &str| tools.iter().find(|t| t.name == name).unwrap();
        let scene = get("location.midi_scene");
        let patch = json!({"id":"100","channel":15,"bank":16383,"program":127});
        assert!(scene.validate(&patch).is_ok());
        for (field, bad) in [
            ("channel", 16),
            ("channel", -1),
            ("bank", -2),
            ("bank", 16384),
            ("program", 128),
        ] {
            let mut invalid = patch.clone();
            invalid[field] = json!(bad);
            assert!(scene.validate(&invalid).is_err());
        }
        let view = get("workspace.midi_view");
        assert!(view.validate(&json!({"kind":"sysex","channel":-1})).is_ok());
        assert!(view.validate(&json!({"kind":"cc","channel":16})).is_err());
        assert!(view.validate(&json!({"kind":"write","channel":1})).is_err());
        let chase = get("console.midi_chase");
        assert!(
            chase
                .validate(&json!({"route":"42","enabled":false}))
                .is_ok()
        );
        assert!(chase.validate(&json!({"route":"42","enabled":1})).is_err());
        let tuning = get("music.tuning");
        for (scl, kbm) in [("", ""), ("Five.scl", ""), ("Five.scl", "Map.KBM")] {
            assert!(
                tuning
                    .validate(&json!({"before":"default","scl":scl,"kbm":kbm}))
                    .is_ok()
            );
        }
        assert!(
            tuning
                .validate(&json!({"before":"","scl":"","kbm":""}))
                .is_err()
        );
        let store = get("music.pattern_store");
        let mut lane = vec![36, 9, 16, 480];
        lane.extend([0, 75, 0].repeat(16));
        assert!(
            store
                .validate(&json!({"bank":7,"before":[],"after":[lane]}))
                .is_ok()
        );
        lane.pop();
        assert!(
            store
                .validate(&json!({"bank":7,"before":[],"after":[lane]}))
                .is_err()
        );
        let seq = get("music.sequence");
        assert!(
            seq.validate(&json!({"clip":"42","tick":0,"sections":[[0,28800,1],[1,1920,2]]}))
                .is_ok()
        );
        assert!(
            seq.validate(&json!({"clip":"42","tick":0,"sections":[[0,28800]]}))
                .is_err()
        );
        let entry = get("workspace.step_entry");
        let mut settings = json!({"clip":"42","action":"configure","tick":0,
            "denominator":8,"shape":"triplet","chord":false});
        assert!(entry.validate(&settings).is_ok());
        settings["denominator"] = json!(7);
        assert!(entry.validate(&settings).is_err());
        assert!(
            get("music.notes")
                .validate(&json!({"clip":"42","mode":"insert",
            "before":[],"after":[[0,60,480,100,1,55]]}))
                .is_ok()
        );
        let mpe = get("music.mpe");
        let row = json!({"clip":"2","zone":"lower","mode":"insert","before":[],"after":[[0,60,480,100,1,55]]});
        assert!(mpe.validate(&row).is_ok());
        for (field, bad) in [
            ("zone", json!("both")),
            ("mode", json!("voicing")),
            ("before", json!([[0, 60, 480, 100, 1]])),
            ("after", json!([[0, 60, 480, 100, 1, 0.5]])),
        ] {
            let mut invalid = row.clone();
            invalid[field] = bad;
            assert!(mpe.validate(&invalid).is_err());
        }
        let expr = get("music.expression");
        let pitch =
            json!({"clip":"2","channel":15,"tick":480,"kind":"pitch","key":-1,"value":16383});
        assert!(expr.validate(&pitch).is_ok());
        for (field, bad) in [
            ("kind", json!("cc")),
            ("key", json!(128)),
            ("channel", json!(16)),
            ("value", json!(16384)),
            ("tick", json!(0.5)),
            ("extra", json!(0)),
        ] {
            let mut invalid = pitch.clone();
            invalid[field] = bad;
            assert!(expr.validate(&invalid).is_err());
        }
        let mode = get("transport.record_mode");
        assert!(mode.validate(&json!({"mode":"replace"})).is_ok());
        assert!(mode.validate(&json!({"mode":"destructive"})).is_err());
        assert!(tools.iter().all(|t| t.name != "music.audition"));
        assert!(
            get("music.note_mode")
                .validate(&json!({"clip":"42","before":"sustained","after":"percussive"}))
                .is_ok()
        );
        assert!(
            get("music.note_mode")
                .validate(&json!({"clip":"42","before":"sustained","after":"drums"}))
                .is_err()
        );
        assert!(get("music.source").read_only);
        let crop = get("music.crop");
        assert!(!crop.read_only);
        let mut edges =
            json!({"clip":"13","source":"17","start":0,"before":[0,7680],"after":[1920,5760]});
        assert!(crop.validate(&edges).is_ok());
        edges["after"] = json!([1920]);
        assert!(crop.validate(&edges).is_err());
        let names = get("music.midnam");
        assert!(names.read_only);
        let mut query = json!({"model":"","mode":"","channel":0,"bank":-1,"program":-1});
        assert!(names.validate(&query).is_ok());
        for (field, bad) in [
            ("channel", 16),
            ("bank", -2),
            ("bank", 16384),
            ("program", 128),
        ] {
            let mut invalid = query.clone();
            invalid[field] = json!(bad);
            assert!(names.validate(&invalid).is_err());
        }
        query["path"] = json!("unlisted.midnam");
        assert!(names.validate(&query).is_err());
        let patch = get("music.program");
        let mut data =
            json!({"clip":"2","channel":0,"tick":0,"bank_msb":127,"bank_lsb":0,"program":0});
        assert!(patch.validate(&data).is_ok());
        data["bank_msb"] = json!(128);
        assert!(patch.validate(&data).is_err());
        data.as_object_mut().unwrap().remove("bank_msb");
        assert!(patch.validate(&data).is_err());
        let packet = json!({"track":"213","slot":"418","indices":[8,12,24],"values":[0.33,0.5,1.],"held":true});
        assert!(get("review.list").read_only);
        assert!(get("review.copy_frame").read_only);
        assert!(get("review.preview_frame").read_only);
        assert!(!get("review.paste_frame").read_only);
        assert!(!get("review.take").read_only);
        assert!(!get("review.cue").read_only);
        assert!(!get("review.frame").read_only);
        assert!(!get("review.add").read_only && !get("review.resolve").read_only);
        let replace = get("cue.replace_text");
        let mut line = json!({"index":0,"token":"a".repeat(64),"lines":["Один", "Два"]});
        assert!(replace.validate(&line).is_ok());
        for invalid in [
            json!([]),
            json!(["Один\nДва"]),
            json!(vec!["x"; 65]),
            json!([1]),
        ] {
            line["lines"] = invalid;
            assert!(replace.validate(&line).is_err());
        }
        line["lines"] = json!(["Текст"]);
        line["token"] = json!("invalid");
        assert!(replace.validate(&line).is_err());
        let filter = get("console.midi_filter");
        let mut channel = json!({"route":"213","source":"input","mode":"filter","mask":65535});
        assert!(filter.validate(&channel).is_ok());
        channel["mask"] = json!(65536);
        assert!(filter.validate(&channel).is_err());
        let review = get("workspace.select_xrun");
        assert!(review.validate(&json!({"forward":true})).is_ok());
        assert!(review.validate(&json!({"forward":1})).is_err());
        assert!(
            review
                .validate(&json!({"forward":true,"play":true}))
                .is_err()
        );
        let keys = get("workspace.plugin_keyboard");
        assert!(
            keys.validate(&json!({"route":"213","slot":"418","enabled":true}))
                .is_ok()
        );
        assert!(
            keys.validate(&json!({"route":"213","slot":"418","enabled":"true"}))
                .is_err()
        );
        assert!(
            keys.validate(&json!({"route":"213","slot":"418","enabled":true,"key":"space"}))
                .is_err()
        );
        let freeze = get("console.freeze");
        assert!(
            freeze
                .validate(&json!({"route":"213","enabled":true}))
                .is_ok()
        );
        assert!(
            freeze
                .validate(&json!({"route":"213","enabled":0}))
                .is_err()
        );
        assert!(
            freeze
                .validate(&json!({"route":"","enabled":false}))
                .is_err()
        );
        let gesture = get("automation.insert_touch");
        assert!(gesture.validate(&packet).is_ok());
        for v in [json!(-0.2), json!(1.01), json!("0")] {
            let mut bad = packet.clone();
            bad["values"][0] = v;
            assert!(gesture.validate(&bad).is_err());
        }
        let mut bad = packet.clone();
        bad["native"] = json!(true);
        assert!(gesture.validate(&bad).is_err());
        assert!(
            get("console.room_listen")
                .validate(&json!({"mode":"pfl"}))
                .is_ok()
        );
        assert!(
            get("console.room_listen")
                .validate(&json!({"mode":"aux"}))
                .is_err()
        );
        assert!(
            get("console.room_switch")
                .validate(&json!({"channel":3,"control":"cut","enabled":true}))
                .is_err()
        );
        assert!(
            get("console.mix_recall")
                .validate(&json!({"slot":1,"routes":[]}))
                .is_ok()
        );
        assert!(
            get("console.mix_recall")
                .validate(&json!({"slot":8,"routes":["1","1"]}))
                .is_err()
        );
        assert!(
            get("console.mix_recall")
                .validate(&json!({"slot":0,"routes":["1"]}))
                .is_err()
        );
        assert!(get("clip.inbox").read_only);
        let pcm = get("clip.import_pcm");
        assert!(!pcm.read_only);
        let mut files = json!({"track":"new","at":0,"quality":"high","files":["voice.wav"]});
        assert!(pcm.validate(&files).is_ok());
        files["quality"] = json!("auto");
        assert!(pcm.validate(&files).is_err());
        let bwf = get("clip.import_bwf");
        assert!(!bwf.read_only);
        let mut stamped = json!({"track":"new","quality":"native","files":["field.wav"]});
        assert!(bwf.validate(&stamped).is_ok());
        stamped["at"] = json!(0);
        assert!(bwf.validate(&stamped).is_err());
        let midi = get("clip.import_midi");
        assert!(!midi.read_only);
        let mut placement = json!({"track":"new","at":0,"files":["Band.mid"],"instrument":"reasonable","split":false});
        assert!(midi.validate(&placement).is_ok());
        placement["split"] = json!(1);
        assert!(midi.validate(&placement).is_err());
        let import = get("clip.import");
        assert!(!import.read_only);
        assert!(
            import
                .validate(&json!({"track":"new","at":0,"files":["Моно.wav"]}))
                .is_ok()
        );
        for files in [
            json!([]),
            json!(["a.wav", "a.wav"]),
            json!([null]),
            json!([""]),
        ] {
            assert!(
                import
                    .validate(&json!({"track":"sources","at":0,"files":files}))
                    .is_err()
            );
        }
        assert!(!tools.iter().any(|t| t.name == "clip.import_batch"));
        assert!(get("session.versions").read_only);
        let branch = get("session.branch");
        assert!(
            branch
                .validate(&json!({"name":"Монтаж","activate":false}))
                .is_ok()
        );
        assert!(
            branch
                .validate(&json!({"name":"","activate":true}))
                .is_err()
        );
        assert!(!branch.read_only);
        assert!(get("console.presets").read_only);
        let preset = get("console.preset");
        assert!(!preset.read_only);
        assert!(
            preset
                .validate(
                    &json!({"route":"1","slot":"2","action":"apply","name":"Zero","new_name":""})
                )
                .is_ok()
        );
        assert!(
            preset
                .validate(
                    &json!({"route":"1","slot":"2","action":"import","name":"Zero","new_name":""})
                )
                .is_err()
        );
        let inline = get("workspace.inline_controls");
        assert!(
            inline
                .validate(&json!({"route":"1","slot":"2","display":true,"ports":[]}))
                .is_ok()
        );
        assert!(
            inline
                .validate(&json!({"route":"1","slot":"2","display":false,"ports":[4,4]}))
                .is_err()
        );
        let queue = get("console.insert_chain");
        for (n, ok) in [(0, false), (1, true), (16, true), (17, false)] {
            assert_eq!(
                queue
                    .validate(
                        &json!({"route":"123","target":"end","uris":vec!["urn:ardour:a-eq";n]})
                    )
                    .is_ok(),
                ok
            );
        }
        let manager = get("workspace.plugin_manager");
        assert!(
            manager
                .validate(&json!({"enabled":true,"query":"","filter":"native"}))
                .is_ok()
        );
        assert!(
            manager
                .validate(&json!({"enabled":true,"query":"","filter":"other"}))
                .is_err()
        );
        assert!(
            get("workspace.hidden_plugin")
                .validate(&json!({"uri":"urn:ardour:a-comp","enabled":true}))
                .is_ok()
        );
        let editors = get("workspace.editor_mode");
        assert!(editors.validate(&json!({"uri":"","mode":"native"})).is_ok());
        assert!(
            editors
                .validate(&json!({"uri":"a","mode":"bridge"}))
                .is_err()
        );
        assert!(
            editors
                .validate(&json!({"uri":"a","mode":"generic","path":"extra"}))
                .is_err()
        );
        assert!(get("cue.list").read_only);
        assert!(
            get("workspace.review")
                .validate(&json!({"frame":0}))
                .is_err()
        );
        assert!(get("music.snapshot").read_only);
        for id in [
            "workspace.status",
            "workspace.review",
            "console.snapshot",
            "video.snapshot",
            "clip.snapshot",
            "clip.spectrum",
            "clip.loudness",
            "clip.find_silence",
            "clip.find_onsets",
            "clip.inspect",
            "clip.fx_list",
            "clip.next_transient",
            "automation.snapshot",
        ] {
            assert!(get(id).read_only);
        }
        for (id, a) in [
            (
                "console.parameter",
                json!({"route":"1","slot":"2","index":1,"value":1.01}),
            ),
            (
                "clip.selection",
                json!({"tracks":["1","1"],"ranges":[[24,96]],"mode":"cut"}),
            ),
            (
                "clip.selection",
                json!({"tracks":["1"],"ranges":[[24,96,98]],"mode":"cut"}),
            ),
            (
                "workspace.select_ranges",
                json!({"tracks":["1"],"ranges":[[-2,96]]}),
            ),
            (
                "workspace.select_ranges",
                json!({"tracks":["1"],"ranges":[]}),
            ),
            ("workspace.select_objects", json!({"regions":["7","7"]})),
            (
                "clip.relocate",
                json!({"regions":["7"],"tracks":["1"],"targets":[],"at":0,"copy":true}),
            ),
            (
                "clip.level",
                json!({"regions":["1"],"tracks":["2"],"db":25}),
            ),
            (
                "clip.trim_edges",
                json!({"tracks":["1"],"regions":["2"],"edge":"last","at":0}),
            ),
            ("clip.paste_group", json!({"tracks":vec!["1";257],"at":0})),
            (
                "console.duplicate",
                json!({"tracks":["1"],"playlist":"new","at":"middle","count":1}),
            ),
            (
                "console.duplicate",
                json!({"tracks":[],"playlist":"copy","at":"first","count":1}),
            ),
            (
                "console.duplicate",
                json!({"tracks":["1","1"],"playlist":"copy","at":"first","count":1}),
            ),
            ("workspace.record_targets", json!({"tracks":["1","1"]})),
            ("workspace.record_targets", json!({"tracks":vec!["1";10]})),
            (
                "console.create",
                json!({"kind":"bus","channels":2,"name":"X","count":0,"master":true}),
            ),
            (
                "console.create",
                json!({"kind":"track","channels":9,"name":"X","count":1,"master":false}),
            ),
            (
                "console.playlist",
                json!({"route":"1","playlist":"2","mode":"erase","name":""}),
            ),
            (
                "console.playlists",
                json!({"tracks":["1","1"],"mode":"copy","group":"","name":"B"}),
            ),
            (
                "clip.time",
                json!({"tracks":["1"],"ranges":[[12,34]],"mode":"overwrite"}),
            ),
            (
                "clip.ripple_paste",
                json!({"tracks":["1"],"all_audio":true,"at":-1}),
            ),
            (
                "clip.points",
                json!({"region":"1","first":0,"last":100,"from":100,"at":101,"write":false,"value":-1}),
            ),
            (
                "console.monitor",
                json!({"route":"1","choice":4,"scope":"all","routes":[]}),
            ),
            ("console.pan", json!({"route":"1","value":-1})),
            ("console.send", json!({"route":"1","target":"2","post":1})),
            (
                "console.send_gain",
                json!({"route":"1","slot":"2","value":-1}),
            ),
            ("console.trim", json!({"route":"1","value":0.09})),
            ("console.width", json!({"route":"1","value":1.1})),
            ("console.move", json!({"route":"1","slot":"2","before":1})),
            ("video.edit", json!({"edit":"init"})),
            (
                "clip.fade",
                json!({"region":"1","edge":"in","shape":"other","length":120}),
            ),
            (
                "clip.point",
                json!({"region":"1","from":0,"at":1,"gain":-2}),
            ),
            ("clip.layer", json!({"region":"1","direction":"elsewhere"})),
            ("clip.slip", json!({"region":"1","offset":-1})),
            ("clip.rename", json!({"region":"1","name":""})),
            ("clip.move", json!({"region":"1","at":1.5})),
            (
                "automation.range",
                json!({"track":"1","start":10,"end":200,"db":12,"ramp_ms":-1}),
            ),
            ("automation.enable", json!({"track":"1","enabled":"true"})),
            ("workspace.summary_height", json!({"height":20})),
            ("workspace.summary_height", json!({"height":241})),
            (
                "workspace.foldback_view",
                json!({"route":"", "enabled":true}),
            ),
            ("workspace.theme", json!({"theme":"unknown"})),
            ("workspace.dialog", json!({"name":"execute","visible":true})),
            ("workspace.dialog", json!({"name":"export","visible":"yes"})),
            ("workspace.panel", json!({"panel":"nope","enabled":true})),
            ("workspace.follow", json!({"mode":"smooth"})),
            ("workspace.show", json!({"page":"bad"})),
        ] {
            assert!(!get(id).read_only);
            assert!(get(id).validate(&a).is_err());
        }
        let mut q = json!({"clip":"42","before":[[0,60,240,96,0,64]],"start":true,"end":false,
          "start_grid":480,"end_grid":480,"threshold":0,"strength":100,"swing":-250});
        assert!(get("music.quantize").validate(&q).is_ok());
        let mut mq = q.clone();
        assert!(get("music.mpe_quantize").validate(&mq).is_err());
        mq["zone"] = json!("upper");
        assert!(get("music.mpe_quantize").validate(&mq).is_ok());
        assert!(get("music.quantize").validate(&mq).is_err());
        for (field, bad) in [
            ("swing", 251),
            ("start_grid", 0),
            ("end_grid", 1921),
            ("strength", 101),
            ("threshold", -1921),
        ] {
            let mut invalid = q.clone();
            invalid[field] = json!(bad);
            assert!(get("music.quantize").validate(&invalid).is_err());
        }
        q["before"] = json!([[0, 60, 96, 0, 64]]);
        assert!(get("music.quantize").validate(&q).is_err());
        assert!(
            get("workspace.piano_selection")
                .validate(&json!({"clip":"42","notes":[],"tools":true}))
                .is_ok()
        );
        let mut a = json!({"clip":"42","tick":0,"key":71,"channel":2,"length":480,"velocity":127});
        assert!(get("music.add").validate(&a).is_ok());
        a["velocity"] = json!(0);
        assert!(get("music.add").validate(&a).is_err());
        assert!(get("music.scene").validate(&json!({"row":-1})).is_ok());
        assert!(
            get("mixer.mute")
                .validate(&json!({"track":"42","muted":true}))
                .is_ok()
        );
        assert!(
            get("transport.auto_play")
                .validate(&json!({"enabled":0}))
                .is_err()
        );
        assert!(get("cue.list").validate(&json!({"first":0})).is_ok());
        assert!(get("cue.scope").validate(&json!({"track":""})).is_err());
        assert!(get("cue.lead").validate(&json!({"ms":30001})).is_err());
        assert!(get("cue.go").validate(&json!({"index":0.5})).is_err());
        assert!(get("cue.visible").validate(&json!({"visible":1})).is_err());
        for v in [
            json!({"track":"1","gain":-0.1}),
            json!({"track":"1","gain":"0"}),
            json!({"gain":1.0}),
        ] {
            assert!(get("mixer.gain").validate(&v).is_err());
        }
        assert!(
            get("mixer.gain")
                .validate(&json!({"track":"42","gain":0.5}))
                .is_ok()
        );
    }
}
