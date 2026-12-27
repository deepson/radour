// SPDX-License-Identifier: GPL-3.0-or-later
//! One bounded, synchronous pass over the upstream routes of an output.
//! Interleave only the final tap. A fanout never advances a fader twice.
use super::{
    DiskPlaylist, File, Result, Session, Source, TrackReader, delivery::Delivery, disk_track,
    network, strip,
};

pub(super) struct Graph(Vec<Route>);

struct Route {
    origin: Origin,
    strip: Delivery,
}

enum Origin {
    Playlist(Box<DiskPlaylist<File>>),
    Bus(Vec<Vec<(usize, usize)>>),
}

impl Graph {
    pub(super) fn prepare(s: &Session, id: &str, bus: bool, local: bool) -> Result<TrackReader> {
        let doc = super::parse_graph(&s.xml)?;
        let root = doc.root_element();
        let plan = if bus {
            network::from_root(root, id)?
        } else {
            // The one-track case needs no connectivity check. Connections
            // after this tap, including the master, are deliberately outside.
            vec![network::Node {
                id: id.to_string(),
                track: true,
                outputs: 0,
                inputs: vec![],
            }]
        };
        if plan.is_empty() || plan.last().is_none_or(|n| n.id != id || n.track == bus) {
            return Err("Не удалось выбрать выход".into());
        }
        let mut routes: Vec<Route> = Vec::with_capacity(plan.len());
        let mut end = 0;
        let mut sources = vec![];
        for node in plan {
            let (origin, state) = if node.track {
                let d = disk_track(s, root, &node.id, None)?;
                end = end.max(d.end);
                sources.extend(d.sources);
                let state = strip::with_pan_root(root, &node.id, d.channels)?;
                (Origin::Playlist(Box::new(d.disk)), state)
            } else {
                for &(i, c) in node.inputs.iter().flatten() {
                    if routes.get(i).is_none_or(|r| c >= r.strip.channels()) {
                        return Err("Отсутствует выходной порт источника".into());
                    }
                }
                let state = strip::with_bus_root(root, &node.id, node.inputs.len())?;
                (Origin::Bus(node.inputs), state)
            };
            let strip = Delivery::from_state(state, s.rate, s.clock, local)?;
            if bus && strip.channels() != node.outputs {
                return Err("Число выходов не совпадает с графом портов".into());
            }
            routes.push(Route { origin, strip });
        }
        let channels = routes.last().ok_or("Пустой граф")?.strip.channels();
        Ok(TrackReader {
            source: Source::Graph(Graph(routes)),
            sources,
            channels,
            end,
        })
    }

    pub(super) fn begin_pass(&mut self) -> Result<()> {
        for route in &mut self.0 {
            route.strip.begin_pass()?;
        }
        Ok(())
    }

    pub(super) fn read(&mut self, at: i64, pcm: &mut [f32]) -> Result<()> {
        let last = self.0.len() - 1;
        let n = pcm.len() / self.0[last].strip.channels();
        for index in 0..=last {
            let (sources, current) = self.0.split_at_mut(index);
            let Route { origin, strip } = &mut current[0];
            match origin {
                Origin::Playlist(disk) => strip.read(disk, at, n)?,
                Origin::Bus(ports) => {
                    for (ch, feeds) in ports.iter().enumerate() {
                        let dst = strip.input(ch, n);
                        // Preserve the first signal bitwise, even -0. Sum
                        // further signals in the order of the input port.
                        let Some((&(i, c), rest)) = feeds.split_first() else {
                            dst.fill(0.);
                            continue;
                        };
                        dst.copy_from_slice(sources[i].strip.output(c, n));
                        for &(i, c) in rest {
                            for (v, x) in dst.iter_mut().zip(sources[i].strip.output(c, n)) {
                                *v += *x;
                            }
                        }
                    }
                    strip.process(at, n)?;
                }
            }
        }
        self.0[last].strip.interleave(pcm);
        // PortExportChannel adds the selected bus into an initially silent
        // buffer. Preserve signed zeros on the isolated pre-port strip tap.
        if matches!(self.0[last].origin, Origin::Bus(_)) {
            for sample in pcm {
                if *sample == 0. {
                    *sample = 0.;
                }
            }
        }
        Ok(())
    }
}
