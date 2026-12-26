local before = daw.session.status()
daw.view.show {panel = "sequencer"}
daw.midi.tempo {bpm = 112}
daw.midi.toggle {step = 3, note = 60}
daw.region.select {index = 0}
daw.region.gain {delta_db = -2}
daw.fx.rename {slot = 0, label = "Баланс"}
return {before = before, after = daw.session.status(), notes = daw.midi.pattern()}
