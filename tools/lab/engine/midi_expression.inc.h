// SPDX-License-Identifier: GPL-3.0-or-later
// MIDI-05. Edit the native event lists, including pressure per pitch.
// The clip origin has already been translated to source time.
// Ardour stores these choices on the source, so linked regions see
// one change. Do not generate intermediate CC points in the source SMF.
void edit_interpolation (std::shared_ptr<MidiRegion> const& clip, Json const& a, int channel, int number, uint64_t& revision) {
    require (a.contains ("kind") && a.contains ("before") && a.contains ("after"), "midi_lane");
    bool cc=a["kind"]=="cc", poly=a["kind"]=="poly", pitch=a["kind"]=="pitch";
    require (cc ? number>0 && number<120 && number!=32 :
             poly ? number>=0 : number==-1 && (pitch || a["kind"]=="pressure"), "midi_lane");
    auto type=cc ? MidiCCAutomation : poly ? MidiNotePressureAutomation : pitch ? MidiPitchBenderAutomation : MidiChannelPressureAutomation;
    Evoral::Parameter param (type,channel,std::max (0,number));
    auto source=clip->midi_source ();
    auto model=clip->model ();
    auto before=source->interpolation_of (param);
    auto previous=midi_style (before);
    require (!previous.empty () && a["before"]==previous,"midi_lane_changed");
    require (a["after"]=="linear" || a["after"]=="discrete","midi_lane");
    auto after=a["after"]=="discrete" ? AutomationList::Discrete : AutomationList::Linear;
    {
        auto lock=model->read_lock ();
        auto control=model->control (param,false);
        require (control && control->list () && !control->list ()->empty (),"midi_lane");
    }
    if (after==before) return;
    edit ({[this,source,param,before,after] (double forward) {
        require (stopped () && graph_editable (), "stop_first");
        require (source->writable () && source->interpolation_of (param)==(forward ? before : after),"midi_lane_changed");
        // InterpolationChanged synchronizes the ControlList and signals
        // ContentsChanged itself. Holding edit_lock here would deadlock.
        source->set_interpolation_of (param, forward ? after : before);
        session.set_dirty ();
    },0,1},revision);
}

void edit_midi_point (std::shared_ptr<MidiRegion> const& clip, Evoral::Parameter param,
                      Temporal::Beats start, int value, uint64_t& revision) {
	auto m = clip->model ();
	auto source = clip->midi_source ();
	Temporal::timepos_t when (start);
	int before = -1;
	bool empty = false;
	auto const style = source->interpolation_of (param);
	{
		auto lock = m->read_lock ();
		auto ctl = m->control (param, false);
		empty = !ctl || !ctl->list () || ctl->list ()->empty ();
		if (ctl && ctl->list ()) for (auto const& point : ctl->list ()->events ()) {
			if (point->when != when) continue;
			require (before == -1, "ambiguous_cc");
			before = int (point->value);
		}
	}
	// Match captured performance data. Native linear automation can
	// otherwise emit bends long before the first note on this channel.
	bool discrete = empty && (param.type () != MidiCCAutomation || param.id () == 74);
	edit ({[this, m, source, param, when, before, value, discrete, style] (double v) {
		require (stopped () && graph_editable (), "stop_first");
		{
			auto lock = m->edit_lock ();
			auto list = m->control (param, true)->list ();
			if (v < 0) list->erase (when, before < 0 ? value : before);
			else if (list->empty ()) list->fast_simple_add (when, v);
			else {
				auto it = std::find_if (list->begin (), list->end (), [&] (auto p) { return p->when == when; });
				if (it != list->end ()) list->modify (it, when, v);
				else list->editor_add (when, v, false);
			}
			m->set_edited (true);
		}
		// InterpolationChanged takes the model control lock itself.
		if (discrete) source->set_interpolation_of (param, v < 0 ? style : AutomationList::Discrete);
		m->ContentsChanged ();
		session.set_dirty ();
	}, double (before), double (value)}, revision);
}

void edit_midi_program (std::shared_ptr<MidiModel> const& m, Temporal::Beats start,
                        int channel, int bank, int program, uint64_t& revision) {
	using Patch = Evoral::PatchChange<Temporal::Beats>;
	MidiModel::PatchChangePtr patch, following;
	{
		auto lock = m->read_lock ();
		auto const& list = m->patch_changes ();
		for (auto i = m->patch_change_lower_bound (start); i != list.end () && (*i)->time () == start; ++i) {
			if ((*i)->channel () != channel) continue;
			require (!patch, "ambiguous_program");
			patch = *i;
			auto next = std::next (i);
			if (next != list.end () && (*next)->time () == start) following = *next;
		}
	}
	if (!patch && program < 0) return;
	if (patch && program >= 0) {
		if (patch->bank () == bank && patch->program () == program) return;
		auto cmd = std::shared_ptr<MidiModel::PatchChangeDiffCommand> (m->new_patch_change_diff_command ());
		if (patch->bank () != bank) cmd->change_bank (patch, bank);
		if (patch->program () != program) cmd->change_program (patch, program);
		edit ({[this, m, cmd] (double forward) {
			require (stopped () && graph_editable (), "stop_first");
			if (forward) m->apply_diff_command_only (cmd.get ());
			else { cmd->undo (); m->set_edited (true); }
			session.set_dirty ();
		}, 0, 1}, revision);
		return;
	}
	if (!patch) patch = std::make_shared<Patch> (start, channel, program, bank);
	// In Ardour 9.8 remove_patch_change_unlocked erases *all* patches
	// with equal time, bank and program, even on other MIDI channels.
	// Erase by identity and keep the order of simultaneous messages.
	edit ({[this, m, patch, following] (double present) {
		require (stopped () && graph_editable (), "stop_first");
		{
			auto lock = m->edit_lock ();
			auto& list = m->patch_changes ();
			auto first = m->patch_change_lower_bound (patch->time ());
			if (present) {
				for (auto i = first; i != list.end () && (*i)->time () == patch->time (); ++i)
					require ((*i)->channel () != patch->channel (), "ambiguous_program");
				if (following) {
					auto at = std::find (first, list.end (), following);
					require (at != list.end (), "ambiguous_program");
					list.insert (at, patch);
				} else m->add_patch_change_unlocked (patch);
			} else {
				auto at = std::find (first, list.end (), patch);
				require (at != list.end (), "ambiguous_program");
				list.erase (at);
			}
			m->set_edited (true);
		}
		m->ContentsChanged ();
		session.set_dirty ();
	}, double (program < 0), double (program >= 0)}, revision);
}
