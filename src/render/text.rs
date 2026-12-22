//! DirectWrite with DM Sans / DM Mono embedded directly from `assets/fonts/`.

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Graphics::DirectWrite::*;

static FONTS: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/DMSans-Regular.ttf"),
    include_bytes!("../../assets/fonts/DMSans-Medium.ttf"),
    include_bytes!("../../assets/fonts/DMSans-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/DMMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/DMMono-Medium.ttf"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Style {
    /// 11 px, DM Sans 400
    Caption,
    /// 12 px, DM Sans 400
    Body,
    /// 12 px, DM Sans 500
    BodyMed,
    /// 13 px, DM Sans 500
    Row,
    /// 13 px, DM Sans 600
    Label,
    /// 15 px, DM Sans 600
    Title,
    /// 16.5 px, DM Sans 600
    TitleBulk,
    /// 11 px, DM Mono 400
    Mono,
    /// 14 px, DM Mono 500
    MonoMid,
    /// 22 px, DM Mono 500
    MonoHero,
}

const STYLE_COUNT: usize = 10;

impl Style {
    fn spec(self) -> (bool, DWRITE_FONT_WEIGHT, f32) {
        match self {
            Style::Caption => (false, DWRITE_FONT_WEIGHT_NORMAL, 11.0),
            Style::Body => (false, DWRITE_FONT_WEIGHT_NORMAL, 12.0),
            Style::BodyMed => (false, DWRITE_FONT_WEIGHT_MEDIUM, 12.0),
            Style::Row => (false, DWRITE_FONT_WEIGHT_MEDIUM, 13.0),
            Style::Label => (false, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0),
            Style::Title => (false, DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.0),
            Style::TitleBulk => (false, DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.5),
            Style::Mono => (true, DWRITE_FONT_WEIGHT_NORMAL, 11.0),
            Style::MonoMid => (true, DWRITE_FONT_WEIGHT_MEDIUM, 14.0),
            Style::MonoHero => (true, DWRITE_FONT_WEIGHT_MEDIUM, 22.0),
        }
    }
}

pub struct Text {
    factory: IDWriteFactory5,
    fonts: Option<IDWriteFontCollection1>,
    formats: [Option<IDWriteTextFormat>; STYLE_COUNT],
}

impl Text {
    pub fn new() -> Result<Self> {
        let factory: IDWriteFactory5 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let fonts = match load_embedded(&factory) {
            Ok(c) => Some(c),
            Err(_e) => {
                crate::log!("embedded fonts failed, using system fallback: {_e:?}");
                None
            }
        };
        Ok(Text { factory, fonts, formats: Default::default() })
    }

    pub fn format(&mut self, style: Style) -> Result<IDWriteTextFormat> {
        if let Some(f) = &self.formats[style as usize] {
            return Ok(f.clone());
        }
        let (mono, weight, size) = style.spec();
        let (family, collection) = match &self.fonts {
            Some(c) => (if mono { "DM Mono" } else { "DM Sans 14pt" }, Some(c.cast::<IDWriteFontCollection>()?)),
            None => (if mono { "Cascadia Mono" } else { "Segoe UI Variable Text" }, None),
        };
        let family = HSTRING::from(family);
        let f = unsafe {
            self.factory.CreateTextFormat(
                &family,
                collection.as_ref(),
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                windows::core::w!("en-us"),
            )?
        };
        unsafe {
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        }
        self.formats[style as usize] = Some(f.clone());
        Ok(f)
    }

    pub fn layout(&mut self, s: &str, style: Style, max_w: f32) -> Result<IDWriteTextLayout> {
        let fmt = self.format(style)?;
        let wide: Vec<u16> = s.encode_utf16().collect();
        let l = unsafe { self.factory.CreateTextLayout(&wide, &fmt, max_w.max(1.0), 100.0)? };
        if matches!(style, Style::Mono | Style::MonoMid | Style::MonoHero) {
            enable_tabular(&self.factory, &l, wide.len() as u32);
        }
        Ok(l)
    }

    pub fn layout_trimmed(&mut self, s: &str, style: Style, max_w: f32) -> Result<IDWriteTextLayout> {
        let l = self.layout(s, style, max_w)?;
        let fmt = self.format(style)?;
        unsafe {
            let sign = self.factory.CreateEllipsisTrimmingSign(&fmt)?;
            let trim = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            l.SetTrimming(&trim, &sign)?;
        }
        Ok(l)
    }

    pub fn layout_wrap(&mut self, s: &str, style: Style, max_w: f32, max_h: f32) -> Result<IDWriteTextLayout> {
        let fmt = self.format(style)?;
        let wide: Vec<u16> = s.encode_utf16().collect();
        let l = unsafe { self.factory.CreateTextLayout(&wide, &fmt, max_w.max(1.0), max_h.max(1.0))? };
        unsafe {
            l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        }
        Ok(l)
    }
}

fn enable_tabular(factory: &IDWriteFactory5, layout: &IDWriteTextLayout, len: u32) {
    if len == 0 {
        return;
    }
    unsafe {
        if let Ok(typo) = factory.CreateTypography() {
            let feat = DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 };
            let _ = typo.AddFontFeature(feat);
            let _ = layout.SetTypography(&typo, DWRITE_TEXT_RANGE { startPosition: 0, length: len });
        }
    }
}

pub fn width(layout: &IDWriteTextLayout) -> f32 {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = layout.GetMetrics(&mut m);
    }
    m.widthIncludingTrailingWhitespace
}

pub fn size(layout: &IDWriteTextLayout) -> (f32, f32) {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = layout.GetMetrics(&mut m);
    }
    (m.widthIncludingTrailingWhitespace, m.height)
}

fn load_embedded(factory: &IDWriteFactory5) -> Result<IDWriteFontCollection1> {
    unsafe {
        let loader = factory.CreateInMemoryFontFileLoader()?;
        factory.RegisterFontFileLoader(&loader)?;
        let builder = factory.CreateFontSetBuilder()?;
        for data in FONTS.iter() {
            let file = loader.CreateInMemoryFontFileReference(
                factory,
                data.as_ptr() as *const _,
                data.len() as u32,
                factory,
            )?;
            builder.AddFontFile(&file)?;
        }
        let set = builder.CreateFontSet()?;
        factory.CreateFontCollectionFromFontSet(&set)
    }
}
