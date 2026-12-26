// SPDX-License-Identifier: GPL-3.0-or-later
// IO-05. Route::output_port_count_changing vetoes removing an output
// needed by the last processor. Use add_port/remove_port like Ardour's
// routing grid, not ensure_io, which bypasses PortCountChanging.
void output_count (Json const& a, Strip const& r, uint64_t& revision) {
    require (graph_editable () && stopped (),"stop_first");
    auto old=r->n_outputs ().n_audio ();
    require (a.contains ("count") && a["count"].is_number_unsigned () &&
             a["count"]>=1 && a["count"]<=32,"invalid_port");
    auto count=a["count"].get<uint32_t> ();
    require (old>0 && old<=32 && (old+1==count || count+1==old || count==old),"bank_width");
    if (count==old) return;
    edit ({[this,r,old,count](double forward) {
        require (graph_editable () && stopped (),"stop_first");
        auto from=forward ? old : count, to=forward ? count : old;
        require (r->n_outputs ().n_audio ()==from && !r->is_singleton () &&
                 !r->is_foldbackbus () && !r->strict_io () && !r->n_inputs ().n_midi () &&
                 !r->n_outputs ().n_midi () && r->n_inputs ().n_audio (),"output_fixed");
        auto io=r->output ();
        if (to<from) {
            require (!io->audio (to)->connected (),"output_busy");
            for (auto const& h:port_hints (r))
                require (h["input"]!=false || h["midi"]!=false || h["channel"]!=to,"output_busy");
        }
        try {
            int err=to>from ? io->add_port ("",DataType::AUDIO) : io->remove_port (io->audio (to));
            require (!err && r->n_outputs ().n_audio ()==to,"output_fixed");
        } catch (AudioEngine::PortRegistrationFailure const&) {
            throw Rejected {"port_unavailable"};
        }
        await_graph ();
        session.set_dirty ();
    },0,1},revision);
}
