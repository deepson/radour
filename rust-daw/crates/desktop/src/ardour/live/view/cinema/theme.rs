// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Theme {
    Graphite,
    #[default]
    Cinema,
    Studio,
    Focus,
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub base: u32,
    pub panel: u32,
    pub raised: u32,
    pub button: u32,
    pub dark: u32,
    pub edge: u32,
    pub dim: u32,
    pub sub: u32,
    pub text: u32,
    pub accent: u32,
    pub needle: u32,
    pub tracks: [u32; 9],
}
impl Theme {
    pub(crate) const ALL: [(Self, &'static str); 4] = [
        (Self::Graphite, "Графит"),
        (Self::Cinema, "Кино"),
        (Self::Studio, "Студия"),
        (Self::Focus, "Фокус"),
    ];
    pub(crate) fn palette(self) -> Palette {
        let (
            [
                base,
                panel,
                raised,
                button,
                dark,
                edge,
                dim,
                sub,
                text,
                accent,
                needle,
            ],
            tracks,
        ) = match self {
            Self::Graphite => (
                [
                    0x15181d, 0x1f2329, 0x282d34, 0x323840, 0x101216, 0x424a54, 0x818c98, 0xb3bcc7,
                    0xedf2f6, 0x5ce3be, 0xff626b,
                ],
                [
                    0x5de1c2, 0xff967c, 0x87aafc, 0xdbb478, 0xc299f4, 0x74c8ee, 0x8ed498, 0xef909b,
                    0xbdb4fa,
                ],
            ),
            Self::Cinema => (
                [
                    0x0e101c, 0x161a29, 0x1d2236, 0x292f48, 0x0a0c17, 0x383e59, 0x797f9f, 0xb2bbd4,
                    0xeef1ff, 0xb6a2ff, 0xffb86b,
                ],
                [
                    0xac94ff, 0x50d9de, 0xf794aa, 0x89a8fd, 0xfbc373, 0x63c5fb, 0x92e1b4, 0xf38868,
                    0x90addf,
                ],
            ),
            Self::Studio => (
                [
                    0xe2e4e6, 0xf0f1f3, 0xfafafa, 0xdfe1e5, 0xc3c6cb, 0xc8cbd0, 0x747a84, 0x535c68,
                    0x202733, 0x195dc9, 0xe04029,
                ],
                [
                    0x3173df, 0xe28364, 0x429892, 0xb28acb, 0xd7ac50, 0x74a1d1, 0xce6c88, 0x679670,
                    0x9382ba,
                ],
            ),
            Self::Focus => (
                [
                    0x131412, 0x1d1e1b, 0x252621, 0x363731, 0x0d0e0c, 0x45463e, 0x838579, 0xbcbdb1,
                    0xf2f1e8, 0xffc152, 0xff7f48,
                ],
                [
                    0xffbc55, 0xa9ce95, 0x91bde5, 0xde8e78, 0xb89bca, 0x8ccac8, 0xe7dfab, 0xe692a8,
                    0xb8b9b0,
                ],
            ),
        };
        Palette {
            base,
            panel,
            raised,
            button,
            dark,
            edge,
            dim,
            sub,
            text,
            accent,
            needle,
            tracks,
        }
    }
}
impl Palette {
    pub(crate) fn light(self) -> bool {
        self.base > 0x888888
    }
    pub(crate) fn hot(self) -> u32 {
        tint(self.accent, self.panel, if self.light() { 15 } else { 24 })
    }
    pub(crate) fn mint(self) -> u32 {
        if self.light() { 0x087457 } else { 0x69e1bd }
    }
    pub(crate) fn alert(self) -> u32 {
        if self.light() { 0xba2039 } else { 0xff6979 }
    }
    pub(crate) fn track(self, route: u32, index: usize) -> u32 {
        if route == 0 {
            return self.tracks[index % self.tracks.len()];
        }
        tint(
            route,
            if self.light() { 0x0c1828 } else { 0xffffff },
            if self.light() { 70 } else { 66 },
        )
    }
}
impl Live {
    pub(crate) fn colors(&self) -> Palette {
        self.views.current.theme.palette()
    }
}
impl Palette {
    pub(crate) fn actor(self, name: &str) -> u32 {
        let hash = name.bytes().fold(0x811c9dc5u32, |x, b| {
            (x ^ u32::from(b)).wrapping_mul(16777619)
        });
        let color = self.tracks[hash as usize % self.tracks.len()];
        if self.light() {
            tint(color, self.text, 56)
        } else {
            color
        }
    }
}
impl Live {
    pub(crate) fn panel_tool(
        &self,
        cx: &Context<Self>,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        on: bool,
        f: impl Fn(&mut Live, &mut Window, &mut Context<Live>) + 'static,
    ) -> Stateful<Div> {
        let c = self.colors();
        tool(cx, id, text, on, f).when(self.cinema(), |b| {
            b.bg(rgb(if on { c.hot() } else { c.button }))
                .text_color(rgb(if on { c.accent } else { c.text }))
                .border_color(rgb(if on { c.accent } else { c.edge }))
        })
    }
}
