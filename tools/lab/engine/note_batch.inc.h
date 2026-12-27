// SPDX-License-Identifier: GPL-3.0-or-later
// ROLL-02, ROLL-04. Operate on a linked MidiModel with one NoteDiffCommand.
// Validate the final state, not successive moves: adjacent notes can translate
// over one another's previous positions without any temporary collision.
// See https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/midi_model.cc
void note_batch (Json const& a, std::shared_ptr<MidiRegion> const& clip, uint64_t& revision)
{
    using Row = std::array<int64_t,6>;
    using D = MidiModel::NoteDiffCommand;
    using Temporal::Beats;
    auto model = clip->model ();
    auto offset = clip->start ().beats ().to_ticks ();
    auto length = clip->length ().beats ().to_ticks ();
    require (stopped () && !capture && !armed () && requested_scene<0, "stop_first");
    bool const mpe = a["op"]=="music.mpe" || a["op"]=="music.mpe_quantize";
    bool const quantize = a["op"]=="music.quantize" || a["op"]=="music.mpe_quantize";
    if (mpe) require (a.contains ("zone") && (a["zone"]=="lower" || a["zone"]=="upper"), "invalid_mpe");
    require (a.contains ("before") && (quantize || (a.contains ("mode") && a.contains ("after"))));
    auto const& before = a["before"];
    auto const& after = quantize ? before : a["after"];
    bool const copy = !quantize && a["mode"]=="copy", remove = !quantize && a["mode"]=="remove";
    bool const voicing = !quantize && !mpe && a["mode"]=="voicing";
    bool const insert = mpe && !quantize && a["mode"]=="insert";
    require (before.is_array () && after.is_array (), "invalid_notes");
    if (insert) {
        require (before.empty () && !after.empty () && after.size ()<=1024, "invalid_notes");
    } else {
        require ((quantize || copy || remove || voicing || a["mode"]=="change") &&
                 before.size ()>=1 && before.size ()<=1024 &&
                 (voicing ? before.size ()<=16 && after.size ()>=1 && after.size ()<=16 : after.size ()==(remove ? 0 : before.size ())), "invalid_notes");
    }
    auto row = [length] (Json const& raw, bool original) -> Row {
        require (raw.is_array () && raw.size ()==6, "invalid_notes");
        for (auto const& x:raw) require (x.is_number_integer () && x>=0 && x<=1000000000, "invalid_notes");
        auto r=raw.get<Row> ();
        require (r[0]<length && r[1]<=127 && r[2]>0 && r[3]>0 && r[3]<=127 && r[4]<=15 && r[5]<=127, "invalid_notes");
        require (original || r[0]+r[2]<=length, "outside_clip");
        return r;
    };
    std::map<Row,size_t> wanted;
    std::vector<Row> next;
    for (size_t i=0;i<before.size ();++i) {
        auto src=row (before[i],true);
        require (wanted.emplace (src,i).second, "ambiguous_note");
        if (!remove && !voicing) {
            auto dest=quantize ? src : row (after[i],false);
            require (src[5]==dest[5],"release_velocity");
            next.push_back (dest);
        }
    }
    if (voicing || insert) for (auto const& dest:after) next.push_back (row (dest,false));
    auto cmd=std::shared_ptr<D> (model->new_note_diff_command ());
    MpeChanges expression;
    bool changed=false;
    {
        auto lock=model->read_lock ();
        std::vector<NotePtr> notes (before.size ());
        // Include hidden leaves before and after the region trim.
        std::map<int,std::vector<std::tuple<int64_t,int64_t,bool>>> lanes;
        for (auto const& n:model->notes ()) {
            Row orig {{n->time ().to_ticks ()-offset,n->note (),n->length ().to_ticks (),
                       n->velocity (),n->channel (),n->off_velocity ()}};
            auto found=wanted.find (orig);
            if (found!=wanted.end ()) {
                auto i=found->second;
                require (!notes[i],"ambiguous_note");
                notes[i]=n;
                if (!copy) continue;
            }
            if (!remove) lanes[int (orig[4]*128+orig[1])].emplace_back (orig[0],orig[0]+orig[2],false);
        }
        for (auto const& n:notes) require (bool (n),"note_conflict");
        if (quantize) {
            // Use the same position as EditingContext::apply_midi_note_edit_op_to_region.
            // Inspect the native changes before accepting an edit that would
            // lose data beyond a trim or collide with an unselected note.
            auto integer = [&a] (char const* field, int lo, int hi) {
                require (a.contains (field) && a[field].is_number_integer () &&
                         a[field]>=lo && a[field]<=hi, "invalid_quantize");
                return a[field].get<int> ();
            };
            require (a.contains ("start") && a["start"].is_boolean () &&
                     a.contains ("end") && a["end"].is_boolean () &&
                     (a["start"]==true || a["end"]==true),"invalid_quantize");
            ARDOUR::Quantize op (a["start"].get<bool> (),a["end"].get<bool> (),
                Beats::ticks (integer ("start_grid",1,1920)), Beats::ticks (integer ("end_grid",1,1920)),
                integer ("strength",0,100), integer ("swing",-250,250), Beats::ticks (integer ("threshold",-1920,1920)));
            std::vector<Evoral::Sequence<Beats>::Notes> selected (1);
            std::map<NotePtr,size_t> indices;
            for (size_t i=0;i<notes.size ();++i) {
                selected.front ().insert (notes[i]);
                indices.emplace (notes[i],i);
            }
            std::unique_ptr<PBD::Command> pending (op (model,clip->source_position ().beats (),selected));
            auto const* diff=dynamic_cast<D const*> (pending.get ());
            require (diff && !diff->adds_or_removes (),"invalid_quantize");
            for (auto const& c:diff->changes ()) {
                auto i=indices.find (c.note);
                require (i!=indices.end () && (c.property==D::StartTime || c.property==D::Length),"invalid_quantize");
                int64_t value=c.new_value.get_beats ().to_ticks ();
                if (c.property==D::StartTime) next[i->second][0]=value-offset;
                else next[i->second][2]=value;
            }
            for (auto const& r:next) require (r[0]>=0 && r[2]>0 && r[0]+r[2]<=length,"outside_clip");
        }
        for (auto const& r:next) lanes[int (r[4]*128+r[1])].emplace_back (r[0],r[0]+r[2],true);
        for (auto& pair:lanes) {
            auto& lane=pair.second;
            std::sort (lane.begin (),lane.end ());
            int64_t all_end=INT64_MIN, edited_end=INT64_MIN;
            for (auto const& [start,end,updated]:lane) {
                require (start>=(updated ? all_end : edited_end),"note_overlap");
                all_end=std::max (all_end,end);
                if (updated) edited_end=end;
            }
        }
        if (mpe) {
            std::vector<Row> src (before.size ());
            for (auto const& [r,i] : wanted) src[i] = r;
            expression = plan_mpe (clip,offset,length,src,next,copy,a["zone"]=="lower" ? 0 : 15);
        }
        auto insert_note = [&cmd,&changed,offset] (Row const& r) {
            auto out=std::make_shared<Note> (r[4],Beats::ticks (offset+r[0]),Beats::ticks (r[2]),r[1],r[3]);
            out->set_id (Evoral::next_event_id ());
            out->set_off_velocity (r[5]);
            cmd->add (out);
            changed=true;
        };
        if (insert) for (auto const& r:next) insert_note (r);
        std::map<int,Row> voices;
        if (voicing) {
            // NoteDiffCommand adds before removing. Retain the identity of
            // pitches shared by both chords so no temporary unison exists.
            auto const base=next.front ();
            std::set<int> unique;
            for (auto const& n:notes) {
                require (n->channel ()==base[4] && unique.emplace (n->note ()).second &&
                         std::abs (n->time ().to_ticks ()-offset-base[0])<=15, "invalid_chord");
            }
            for (auto const& r:next) {
                require (r[0]==base[0] && r[4]==base[4] && voices.emplace (r[1],r).second, "invalid_chord");
                if (!unique.count (r[1])) insert_note (r);
            }
        }
        for (size_t i=0;i<notes.size ();++i) {
            auto n=notes[i];
            if (remove || (voicing && !voices.count (n->note ()))) {
                cmd->remove (n);
                changed=true;
                continue;
            }
            auto const& r=voicing ? voices.at (n->note ()) : next[i];
            require (r[5]==n->off_velocity (),"release_velocity");
            auto start=Beats::ticks (offset+r[0]), duration=Beats::ticks (r[2]);
            if (copy) {
                insert_note (r);
                continue;
            }
            if (start!=n->time ()) {cmd->change (n,D::StartTime,start);changed=true;}
            if (duration!=n->length ()) {cmd->change (n,D::Length,duration);changed=true;}
            if (r[1]!=n->note ()) {cmd->change (n,D::NoteNumber,uint8_t (r[1]));changed=true;}
            if (r[3]!=n->velocity ()) {cmd->change (n,D::Velocity,uint8_t (r[3]));changed=true;}
            if (r[4]!=n->channel ()) {cmd->change (n,D::Channel,uint8_t (r[4]));changed=true;}
        }
    }
    if (!changed) return;
    edit ({[this,model,cmd,source=clip->midi_source (),expression=std::move (expression)](double forward) {
        require (stopped () && !capture && !armed () && requested_scene<0,"stop_first");
        apply_mpe (model,source,expression,forward);
        if (forward) model->apply_diff_command_only (cmd.get ());
        else {cmd->undo ();model->set_edited (true);}
        session.set_dirty ();
    },0,1},revision);
}
