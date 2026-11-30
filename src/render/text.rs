//! DirectWrite with DM Sans / DM Mono embedded in the exe.
//!
//! The fonts are registered through an in-memory font file loader. The loader
//! is given the factory as the "owner" object, which tells DirectWrite the
//! bytes stay alive on their own, so it reads them straight out of the exe
//! image instead of copying them to the heap.

use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Graphics::DirectWrite::*;

static FONTS: [&[u8]; 5] = [
    include_bytes!("../../assets/fonts/DMSans-Regular.ttf"),
    include_bytes!("../../assets/fonts/DMSans-Medium.ttf"),
    include_bytes!("../../assets/fonts/DMSans-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/DMMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/DMMono-Medium.ttf"),
];

/// The type scale. Sizes are logical pixels at 100% DPI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Style {
    /// 15 px, DM Sans 600. Track titles, headings.
    Title,
    /// 12 px, DM Sans 400.
    Body,
    /// 11 px, DM Sans 400.
    Caption,
    /// 11 px, DM Mono 400. Small readouts.
    Mono,
    /// 26 px, DM Mono 500. Big readouts (clock, timer).
    MonoLarge,
    /// 17 px, DM Mono 500. Values in alert pills (percentages).
    MonoMid,
    /// 16 px, DM Sans 600. Large pill titles (Quick Share).
    Heading,
    /// 13 px, DM Sans 600. Button labels, chips.
    Label,
    /// 13 px, DM Sans 400. Secondary lines in large pills.
    Detail,
}

const STYLE_COUNT: usize = 9;

impl Style {
    fn spec(self) -> (bool, DWRITE_FONT_WEIGHT, f32) {
        match self {
            Style::Title => (false, DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.0),
            Style::Body => (false, DWRITE_FONT_WEIGHT_NORMAL, 12.0),
            Style::Caption => (false, DWRITE_FONT_WEIGHT_NORMAL, 11.0),
            Style::Mono => (true, DWRITE_FONT_WEIGHT_NORMAL, 11.0),
            Style::MonoLarge => (true, DWRITE_FONT_WEIGHT_MEDIUM, 26.0),
            Style::MonoMid => (true, DWRITE_FONT_WEIGHT_MEDIUM, 17.0),
            Style::Heading => (false, DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.0),
            Style::Label => (false, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0),
            Style::Detail => (false, DWRITE_FONT_WEIGHT_NORMAL, 13.0),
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

    fn format(&mut self, style: Style) -> Result<IDWriteTextFormat> {
        if let Some(f) = &self.formats[style as usize] {
            return Ok(f.clone());
        }
        let (mono, weight, size) = style.spec();
        let (family, collection) = match &self.fonts {
            // The static instances are cut at the 14pt optical size, hence the family name.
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

    /// Lays out a single line of text.
    pub fn layout(&mut self, s: &str, style: Style, max_w: f32) -> Result<IDWriteTextLayout> {
        let fmt = self.format(style)?;
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.factory.CreateTextLayout(&wide, &fmt, max_w, 100.0) }
    }
}

impl Text {
    /// Single line that ends in "…" if it would overflow `max_w`.
    pub fn layout_trimmed(&mut self, s: &str, style: Style, max_w: f32) -> Result<IDWriteTextLayout> {
        let l = self.layout(s, style, max_w)?;
        let fmt = self.format(style)?;
        unsafe {
            let sign = self.factory.CreateEllipsisTrimmingSign(&fmt)?;
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            l.SetTrimming(&trim, &sign)?;
        }
        Ok(l)
    }
}

/// Measured width of a layout, in logical pixels.
pub fn width(layout: &IDWriteTextLayout) -> f32 {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = layout.GetMetrics(&mut m);
    }
    m.widthIncludingTrailingWhitespace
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
                factory, // owner: keeps "the data" alive → no copy
            )?;
            builder.AddFontFile(&file)?;
        }
        let set = builder.CreateFontSet()?;
        let c = factory.CreateFontCollectionFromFontSet(&set)?;
        #[cfg(debug_assertions)]
        {
            for i in 0..c.GetFontFamilyCount() {
                if let Ok(fam) = c.GetFontFamily(i) {
                    if let Ok(names) = fam.GetFamilyNames() {
                        let mut buf = [0u16; 64];
                        let _ = names.GetString(0, &mut buf);
                        let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
                        crate::log!("font family: {}", String::from_utf16_lossy(&buf[..n]));
                    }
                }
            }
        }
        Ok(c)
    }
}
