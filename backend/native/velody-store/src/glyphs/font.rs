//! A typeface read as fontTools 4.68 reads it: which glyph a character has, how wide it is at a weight, and the steps of the pen
//! over its outline. The numbers are reckoned in floating point as fontTools reckons them, so that a letter comes out to the same
//! thousandth of an em.

use super::woff2::{self, Bytes};
use read_fonts::ps::cff::CffFontRef;
use read_fonts::ps::charstring::CommandSink;
use read_fonts::tables::cmap::{Cmap, CmapSubtable};
use read_fonts::tables::glyf::{Anchor, CompositeGlyph, CompositeGlyphFlags, Glyph as GlyfGlyph};
use read_fonts::tables::gvar::Gvar;
use read_fonts::tables::hvar::Hvar;
use read_fonts::tables::{avar::Avar, fvar::Fvar, loca::Loca};
use read_fonts::types::{F2Dot14, Fixed, GlyphId, Tag};
use read_fonts::{FontData, FontRead, FontRef, ReadArgs, ReadError};
use std::borrow::Cow;
use velody_logic::glyphs::{Point, Stroke};

/// A typeface that cannot be read.
#[derive(Debug)]
pub struct Broken(pub &'static str);

impl From<ReadError> for Broken {
    fn from(_: ReadError) -> Self {
        Self("a table that cannot be read")
    }
}

pub(super) type Result<T, E = Broken> = std::result::Result<T, E>;

/// Composites of composites go no deeper than this.
const DEPTH: u8 = 16;
const ON: u8 = 1;
const CUBIC: u8 = 0x80;

#[derive(Clone)]
pub(super) struct Component {
    gid: u32,
    x: i32,
    y: i32,
    /// xx, xy, yx, yy as fontTools names them: x' = xx·x + yx·y + dx, y' = xy·x + yy·y + dy.
    matrix: [f64; 4],
}

impl Component {
    /// The components of one glyph off the composite stream of a WOFF2 file, and whether instructions follow them.
    pub(super) fn read_all(stream: &mut Bytes<'_>) -> Result<(Vec<Self>, bool)> {
        let mut parts = Vec::new();
        let mut instructed = false;
        loop {
            let flags = stream.u16()?;
            let gid = u32::from(stream.u16()?);
            if flags & 0x0002 == 0 {
                return Err(Broken("a component set by points"));
            }
            let (x, y) = if flags & 0x0001 != 0 {
                (i32::from(stream.i16()?), i32::from(stream.i16()?))
            } else {
                let [x, y] = stream.u16()?.to_be_bytes();
                (i32::from(x.cast_signed()), i32::from(y.cast_signed()))
            };
            let mut scale = || stream.i16().map(|v| f64::from(v) / 16384.0);
            let matrix = if flags & 0x0008 != 0 {
                let s = scale()?;
                [s, 0.0, 0.0, s]
            } else if flags & 0x0040 != 0 {
                [scale()?, 0.0, 0.0, scale()?]
            } else if flags & 0x0080 != 0 {
                [scale()?, scale()?, scale()?, scale()?]
            } else {
                [1.0, 0.0, 0.0, 1.0]
            };
            parts.push(Self { gid, x, y, matrix });
            instructed |= flags & 0x0100 != 0;
            if flags & 0x0020 == 0 {
                return Ok((parts, instructed));
            }
        }
    }

    fn of(composite: &CompositeGlyph<'_>) -> Result<Vec<Self>> {
        composite
            .components()
            .map(|c| {
                let Anchor::Offset { x, y } = c.anchor else { return Err(Broken("a component set by points")) };
                let t = c.transform;
                let f = |v: F2Dot14| f64::from(v.to_f32());
                let matrix = if c.flags.intersects(
                    CompositeGlyphFlags::WE_HAVE_A_SCALE
                        | CompositeGlyphFlags::WE_HAVE_AN_X_AND_Y_SCALE
                        | CompositeGlyphFlags::WE_HAVE_A_TWO_BY_TWO,
                ) {
                    // the second number in the file is what fontTools calls xy
                    [f(t.xx), f(t.yx), f(t.xy), f(t.yy)]
                } else {
                    [1.0, 0.0, 0.0, 1.0]
                };
                Ok(Self { gid: c.glyph.to_u32(), x: i32::from(x), y: i32::from(y), matrix })
            })
            .collect()
    }
}

#[derive(Clone)]
pub(super) enum Glyph {
    Empty,
    Simple { x_min: i32, ends: Vec<usize>, points: Vec<(i32, i32)>, flags: Vec<u8> },
    Composite { x_min: i32, parts: Vec<Component> },
}

impl Glyph {
    fn x_min(&self) -> i32 {
        match self {
            Self::Empty => 0,
            Self::Simple { x_min, .. } | Self::Composite { x_min, .. } => *x_min,
        }
    }
}

/// An affine map, `[xx, xy, yx, yy, dx, dy]`.
type Map = [f64; 6];
const SAME: Map = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn mapped([xx, xy, yx, yy, dx, dy]: Map, (x, y): Point) -> Point {
    (xx * x + yx * y + dx, xy * x + yy * y + dy)
}

/// `outer.transform(inner)`: first `inner`, then `outer`.
fn composed([a, b, c, d, e, f]: Map, [xx, xy, yx, yy, dx, dy]: Map) -> Map {
    [xx * a + xy * c, xx * b + xy * d, yx * a + yy * c, yx * b + yy * d, a * dx + c * dy + e, b * dx + d * dy + f]
}

/// A glyph at a weight.
struct Instance<'a> {
    glyph: Cow<'a, Glyph>,
    /// Its points, or where its components stand.
    points: Vec<Point>,
    /// The left and the right of the four points that stand for its metrics.
    left: f64,
    right: f64,
}

/// Region of one axis: start, peak, end, in normalized units.
type Region = (f64, f64, f64);

/// How much a master with that support counts at the location (fontTools `supportScalar`).
fn scalar(location: &[f64], regions: impl Iterator<Item = Region>) -> f64 {
    let mut scalar = 1.0;
    for (axis, (lower, peak, upper)) in regions.enumerate() {
        if peak == 0.0 || lower > peak || peak > upper || lower < 0.0 && upper > 0.0 {
            continue;
        }
        let v = location.get(axis).copied().unwrap_or(0.0);
        if v == peak {
            continue;
        }
        if v <= lower || upper <= v {
            return 0.0;
        }
        scalar *= if v < peak { (v - lower) / (peak - lower) } else { (v - upper) / (peak - upper) };
    }
    scalar
}

/// `otRound`.
fn rounded(v: f64) -> f64 {
    (v + 0.5).floor()
}

/// The deltas of the points of `coords` between two that have their own (fontTools `iup_segment`).
fn between(out: &mut Vec<Point>, coords: &[Point], (c1, d1): (Point, Point), (c2, d2): (Point, Point)) {
    let along = |x: f64, x1: f64, x2: f64, d1: f64, d2: f64| {
        if x1 == x2 {
            return if d1 == d2 { d1 } else { 0.0 };
        }
        let (x1, x2, d1, d2) = if x1 > x2 { (x2, x1, d2, d1) } else { (x1, x2, d1, d2) };
        if x <= x1 {
            d1
        } else if x >= x2 {
            d2
        } else {
            let nudge = (x - x1) * ((d2 - d1) / (x2 - x1));
            d1 + nudge
        }
    };
    out.extend(coords.iter().map(|&(x, y)| (along(x, c1.0, c2.0, d1.0, d2.0), along(y, c1.1, c2.1, d1.1, d2.1))));
}

/// The deltas of one contour, those that are left out worked out from their neighbours (fontTools `iup_contour`).
fn contour_deltas(out: &mut Vec<Point>, deltas: &[Option<Point>], coords: &[Point]) {
    let known: Vec<(usize, Point, Point)> = deltas.iter().zip(coords).enumerate().filter_map(|(i, (d, c))| d.map(|d| (i, *c, d))).collect();
    let (Some(&(first, c1, d1)), Some(&(last, c2, d2))) = (known.first(), known.last()) else {
        out.extend(std::iter::repeat_n((0.0, 0.0), deltas.len()));
        return;
    };
    let part = |from: usize, to: usize| coords.get(from..to).unwrap_or_default();
    between(out, part(0, first), (c1, d1), (c2, d2));
    out.push(d1);
    for ((start, c1, d1), (end, c2, d2)) in known.iter().copied().zip(known.iter().copied().skip(1)) {
        between(out, part(start.saturating_add(1), end), (c1, d1), (c2, d2));
        out.push(d2);
    }
    between(out, part(last.saturating_add(1), coords.len()), (c2, d2), (c1, d1));
}

pub(super) struct Font {
    data: Vec<u8>,
    tables: Vec<([u8; 4], usize, usize)>,
    /// The glyphs of a transformed `glyf`; else they are read from the table when asked for.
    glyphs: Option<Vec<Glyph>>,
    short_metrics: bool,
    units: f64,
}

impl Font {
    /// A WOFF2 file, or an SFNT one or the first face of a collection.
    pub(super) fn open(file: Vec<u8>) -> Result<Self> {
        let (data, tables, glyphs, short_metrics) = if file.starts_with(b"wOF2") {
            let unpacked = woff2::unpack(&file)?;
            (unpacked.data, unpacked.tables, unpacked.glyphs, unpacked.short_metrics)
        } else {
            let font = FontRef::from_index(&file, 0)?;
            let tables = font
                .table_directory()
                .table_records()
                .iter()
                .filter_map(|record| {
                    let from = usize::try_from(record.offset()).ok()?;
                    let length = usize::try_from(record.length()).ok()?;
                    Some((record.tag().to_be_bytes(), from, length))
                })
                .collect();
            (file, tables, None, false)
        };
        let mut font = Self { data, tables, glyphs, short_metrics, units: 0.0 };
        let mut head = Bytes(font.required(b"head")?);
        head.take(18)?;
        font.units = f64::from(head.u16()?);
        if font.units == 0.0 {
            return Err(Broken("no units"));
        }
        Ok(font)
    }

    /// Font units of an em.
    pub(super) fn units(&self) -> f64 {
        self.units
    }

    fn table(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        let &(_, from, length) = self.tables.iter().find(|(name, _, _)| name == tag)?;
        self.data.get(from..from.checked_add(length)?)
    }

    fn required(&self, tag: &[u8; 4]) -> Result<&[u8]> {
        self.table(tag).ok_or(Broken("a table is missing"))
    }

    fn read<'a, T: FontRead<'a> + ReadArgs<Args = ()>>(&'a self, tag: &[u8; 4]) -> Result<Option<T>> {
        Ok(self.table(tag).map(|table| T::read(FontData::new(table))).transpose()?)
    }

    /// The glyph of a character in the best Unicode `cmap`, chosen as fontTools chooses it.
    pub(super) fn gid(&self, code: char) -> Result<Option<u32>> {
        let cmap: Cmap<'_> = self.read(b"cmap")?.ok_or(Broken("no cmap"))?;
        let records = cmap.encoding_records();
        let best = [(3, 10), (0, 6), (0, 4), (3, 1), (0, 3), (0, 2), (0, 1), (0, 0)]
            .iter()
            .find_map(|&(platform, encoding)| records.iter().find(|r| r.platform_id() as u16 == platform && r.encoding_id() == encoding));
        let subtable = best.ok_or(Broken("no Unicode cmap"))?.subtable(cmap.offset_data())?;
        let gid = match subtable {
            CmapSubtable::Format0(t) => {
                usize::try_from(u32::from(code)).ok().and_then(|at| t.glyph_id_array().get(at)).map(|&gid| u32::from(gid))
            }
            CmapSubtable::Format4(t) => t.map_codepoint(code).map(GlyphId::to_u32),
            CmapSubtable::Format6(t) => t.map_codepoint(code).map(GlyphId::to_u32),
            CmapSubtable::Format12(t) => t.map_codepoint(code).map(GlyphId::to_u32),
            CmapSubtable::Format13(t) => t.map_codepoint(code).map(GlyphId::to_u32),
            CmapSubtable::Format2(_)
            | CmapSubtable::Format8(_)
            | CmapSubtable::Format10(_)
            | CmapSubtable::Format14(_)
            | CmapSubtable::Format15(_) => {
                return Err(Broken("a cmap of a form that is not read"));
            }
        };
        Ok(gid.filter(|&gid| gid != 0))
    }

    /// Where the weight lies on the axes of a variable typeface, normalized; `None` for one that does not vary.
    fn location(&self, weight: i64) -> Result<Option<Vec<f64>>> {
        let Some(fvar) = self.read::<Fvar<'_>>(b"fvar")? else { return Ok(None) };
        let avar = self.read::<Avar<'_>>(b"avar")?;
        let mut maps = match &avar {
            Some(avar) if avar.version().major > 1 => return Err(Broken("an avar table of version 2")),
            Some(avar) => Some(avar.axis_segment_maps().iter()),
            None => None,
        };
        let mut location = Vec::new();
        for axis in fvar.axes()? {
            let (low, usual, high) = (axis.min_value().to_f64(), axis.default_value().to_f64(), axis.max_value().to_f64());
            if !(low <= usual && usual <= high) {
                return Err(Broken("an axis out of order"));
            }
            let wanted = if axis.axis_tag() == Tag::new(b"wght") { weight as f64 } else { usual };
            let v = wanted.min(high).max(low);
            let normal = if v == usual || low == high {
                0.0
            } else if v < usual && low != usual || v > usual && high == usual {
                (v - usual) / (usual - low)
            } else {
                (v - usual) / (high - usual)
            };
            let segments: Vec<(f64, f64)> = match maps.as_mut().and_then(Iterator::next) {
                Some(map) => map?
                    .axis_value_maps()
                    .iter()
                    .map(|m| (f64::from(m.from_coordinate().to_f32()), f64::from(m.to_coordinate().to_f32())))
                    .collect(),
                None => Vec::new(),
            };
            location.push(piecewise(normal, &segments));
        }
        Ok(Some(location))
    }

    /// The advance of a glyph and, when the table has it, its left side bearing.
    fn metrics(&self, gid: u32) -> Result<(u16, Option<i16>)> {
        let mut hhea = Bytes(self.required(b"hhea")?);
        hhea.take(34)?;
        let long = usize::from(hhea.u16()?);
        let mut maxp = Bytes(self.required(b"maxp")?);
        maxp.take(4)?;
        let glyphs = usize::from(maxp.u16()?);
        let gid = usize::try_from(gid).ok().filter(|&gid| gid < glyphs).ok_or(Broken("no such glyph"))?;
        let table = self.required(b"hmtx")?;
        let at = gid.min(long.checked_sub(1).ok_or(Broken("no metrics"))?);
        let number = |from: usize| -> Result<u16> {
            let mut bytes = Bytes(table.get(from..).ok_or(Broken("metrics cut short"))?);
            bytes.u16()
        };
        if !self.short_metrics {
            let advance = number(at.saturating_mul(4))?;
            let bearing = if gid < long {
                number(gid.saturating_mul(4).saturating_add(2))?
            } else {
                number(long.saturating_mul(4).saturating_add((gid.saturating_sub(long)).saturating_mul(2)))?
            };
            return Ok((advance, Some(bearing.cast_signed())));
        }
        // flags, the advances, then the bearings of the first and of the others, where each is there
        let flags = *table.first().ok_or(Broken("no metrics"))?;
        let advance = number(at.saturating_mul(2).saturating_add(1))?;
        let mut from = long.saturating_mul(2).saturating_add(1);
        if flags & 1 == 0 {
            if gid < long {
                return Ok((advance, Some(number(from.saturating_add(gid.saturating_mul(2)))?.cast_signed())));
            }
            from = from.saturating_add(long.saturating_mul(2));
        }
        if gid >= long && flags & 2 == 0 {
            let at = from.saturating_add(gid.saturating_sub(long).saturating_mul(2));
            return Ok((advance, Some(number(at)?.cast_signed())));
        }
        Ok((advance, None))
    }

    /// What `HVAR` adds to the advance at the location.
    fn advance_delta(&self, hvar: &Hvar<'_>, gid: u32, location: &[f64]) -> Result<f64> {
        let (outer, inner) = match hvar.advance_width_mapping() {
            Some(map) => {
                let at = map?.get(gid)?;
                (at.outer, at.inner)
            }
            None => match u16::try_from(gid) {
                Ok(inner) => (0, inner),
                Err(_) => return Ok(0.0),
            },
        };
        let store = hvar.item_variation_store()?;
        let regions = store.variation_region_list()?.variation_regions();
        let Some(data) = store.item_variation_data().get(usize::from(outer)) else { return Ok(0.0) };
        let data = data?;
        if inner >= data.item_count() {
            return Ok(0.0);
        }
        let mut delta = 0.0;
        for (region, d) in data.region_indexes().iter().zip(data.delta_set(inner)) {
            let region = regions.get(usize::from(region.get()))?;
            let axes = region.region_axes().iter().map(|a| {
                let f = |v: F2Dot14| f64::from(v.to_f32());
                (f(a.start_coord()), f(a.peak_coord()), f(a.end_coord()))
            });
            let s = scalar(location, axes);
            if s != 0.0 {
                delta += f64::from(d) * s;
            }
        }
        Ok(delta)
    }

    fn glyph(&self, gid: u32) -> Result<Cow<'_, Glyph>> {
        let at = usize::try_from(gid).map_err(|_large| Broken("no such glyph"))?;
        if let Some(glyphs) = &self.glyphs {
            return glyphs.get(at).map(Cow::Borrowed).ok_or(Broken("no such glyph"));
        }
        let mut head = Bytes(self.required(b"head")?);
        head.take(50)?;
        let loca = Loca::read(FontData::new(self.required(b"loca")?), head.u16()? != 0)?;
        let (Some(from), Some(to)) = (loca.get_raw(at), loca.get_raw(at.saturating_add(1))) else {
            return Err(Broken("no such glyph"));
        };
        let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else { return Err(Broken("no such glyph")) };
        if from == to {
            return Ok(Cow::Owned(Glyph::Empty));
        }
        let bytes = self.required(b"glyf")?.get(from..to).ok_or(Broken("no such glyph"))?;
        Ok(Cow::Owned(match GlyfGlyph::read(FontData::new(bytes))? {
            GlyfGlyph::Simple(simple) => {
                let ends = simple.end_pts_of_contours().iter().map(|end| usize::from(end.get())).collect();
                let (mut points, mut flags) = (Vec::new(), Vec::new());
                for p in simple.points() {
                    points.push((i32::from(p.x), i32::from(p.y)));
                    flags.push(u8::from(p.on_curve) | if p.cubic { CUBIC } else { 0 });
                }
                Glyph::Simple { x_min: i32::from(simple.x_min()), ends, points, flags }
            }
            GlyfGlyph::Composite(composite) => Glyph::Composite { x_min: i32::from(composite.x_min()), parts: Component::of(&composite)? },
        }))
    }

    /// A glyph with its points moved by `gvar` to the location.
    fn instance(&self, gid: u32, location: Option<(&[f64], &Gvar<'_>)>) -> Result<Instance<'_>> {
        let glyph = self.glyph(gid)?;
        let (advance, bearing) = self.metrics(gid)?;
        let left = f64::from(glyph.x_min()) - f64::from(bearing.map_or_else(|| glyph.x_min(), i32::from));
        let right = left + f64::from(advance);
        let (mut points, ends): (Vec<Point>, Vec<usize>) = match &*glyph {
            Glyph::Empty => (Vec::new(), Vec::new()),
            Glyph::Simple { points, ends, .. } => (points.iter().map(|&(x, y)| (f64::from(x), f64::from(y))).collect(), ends.clone()),
            Glyph::Composite { parts, .. } => {
                (parts.iter().map(|c| (f64::from(c.x), f64::from(c.y))).collect(), (0..parts.len()).collect())
            }
        };
        // the four points that stand for the metrics, as `gvar` has them after the others
        points.extend([(rounded(left), 0.0), (rounded(right), 0.0), (0.0, 0.0), (0.0, 0.0)]);
        let data = match location {
            Some((at, gvar)) => gvar.glyph_variation_data(GlyphId::new(gid))?.map(|data| (at, data)),
            None => None,
        };
        if let Some((location, data)) = data {
            let original = points.clone();
            let count = original.len();
            for tuple in data.tuples() {
                let peak = tuple.peak();
                let (start, end) = (tuple.intermediate_start(), tuple.intermediate_end());
                let region = (0..peak.len()).map(|axis| {
                    let f = |v: Option<F2Dot14>| v.map_or(0.0, |v| f64::from(v.to_f32()));
                    let p = f(peak.get(axis));
                    match (&start, &end) {
                        (Some(start), Some(end)) => (f(start.get(axis)), p, f(end.get(axis))),
                        _ => (p.min(0.0), p, p.max(0.0)),
                    }
                });
                let s = scalar(location, region);
                if s == 0.0 {
                    continue;
                }
                let mut deltas: Vec<Option<Point>> = vec![None; count];
                for delta in tuple.deltas() {
                    if let Some(slot) = deltas.get_mut(usize::from(delta.position)) {
                        *slot = Some((f64::from(delta.x_delta), f64::from(delta.y_delta)));
                    }
                }
                let mut full = Vec::with_capacity(count);
                if deltas.iter().all(Option::is_some) {
                    full.extend(deltas.iter().flatten());
                } else {
                    let mut from = 0;
                    let own = count.saturating_sub(4);
                    for end in ends.iter().copied().chain(own..count) {
                        let to = end.saturating_add(1);
                        let (Some(d), Some(c)) = (deltas.get(from..to), original.get(from..to)) else {
                            return Err(Broken("a contour out of order"));
                        };
                        contour_deltas(&mut full, d, c);
                        from = to;
                    }
                }
                for (point, delta) in points.iter_mut().zip(full) {
                    point.0 += delta.0 * s;
                    point.1 += delta.1 * s;
                }
            }
        }
        let [(left, _), (right, _), ..] = points.split_off(points.len().saturating_sub(4))[..] else {
            return Err(Broken("no metrics"));
        };
        Ok(Instance { glyph, points, left, right })
    }

    /// The advance of a glyph and the steps of the pen over it, at a weight.
    pub(super) fn draw(&self, gid: u32, weight: Option<i64>) -> Result<(f64, Vec<Stroke>)> {
        let location = match weight {
            Some(weight) => self.location(weight)?,
            None => None,
        };
        let (advance, bearing) = self.metrics(gid)?;
        let mut width = f64::from(advance);
        let hvar = self.read::<Hvar<'_>>(b"HVAR")?;
        if let (Some(location), Some(hvar)) = (&location, &hvar) {
            width += self.advance_delta(hvar, gid, location)?;
        }
        let mut strokes = Vec::new();
        if let Some(cff) = self.table(b"CFF ") {
            self.charstring(cff, gid, &mut strokes)?;
            return Ok((width, strokes));
        }
        if self.table(b"CFF2").is_some() {
            return Err(Broken("a CFF2 typeface"));
        }
        let gvar = self.read::<Gvar<'_>>(b"gvar")?;
        let location = location.as_deref().zip(gvar.as_ref());
        let instance = self.instance(gid, location)?;
        let offset = if location.is_some() {
            if hvar.is_none() {
                width = rounded(instance.right - instance.left);
            }
            rounded(-instance.left)
        } else {
            f64::from(bearing.map_or_else(|| instance.glyph.x_min(), i32::from)) - f64::from(instance.glyph.x_min())
        };
        self.strokes(&instance, offset, SAME, location, DEPTH, &mut strokes)?;
        Ok((width, strokes))
    }

    /// `Glyph.draw`: the offset moves a simple glyph that is not a component of another.
    fn strokes(
        &self,
        instance: &Instance<'_>,
        offset: f64,
        map: Map,
        location: Option<(&[f64], &Gvar<'_>)>,
        depth: u8,
        out: &mut Vec<Stroke>,
    ) -> Result<()> {
        match &*instance.glyph {
            Glyph::Empty => {}
            Glyph::Composite { parts, .. } => {
                let depth = depth.checked_sub(1).ok_or(Broken("components without end"))?;
                for (part, &(x, y)) in parts.iter().zip(&instance.points) {
                    let [xx, xy, yx, yy] = part.matrix;
                    let inner = composed(map, [xx, xy, yx, yy, x, y]);
                    let component = self.instance(part.gid, location)?;
                    self.strokes(&component, 0.0, inner, location, depth, out)?;
                }
            }
            Glyph::Simple { ends, flags, .. } => {
                let mut from = 0;
                for &end in ends {
                    let to = end.saturating_add(1);
                    let (Some(points), Some(flags)) = (instance.points.get(from..to), flags.get(from..to)) else {
                        return Err(Broken("a contour out of order"));
                    };
                    let points: Vec<Point> = points.iter().map(|&(x, y)| mapped(map, (x + offset, y))).collect();
                    contour(points, flags, out)?;
                    from = to;
                }
            }
        }
        Ok(())
    }

    fn charstring(&self, table: &[u8], gid: u32, out: &mut Vec<Stroke>) -> Result<()> {
        struct Pen<'a>(&'a mut Vec<Stroke>);
        impl CommandSink for Pen<'_> {
            fn move_to(&mut self, x: Fixed, y: Fixed) {
                self.0.push(Stroke::Move((x.to_f64(), y.to_f64())));
            }
            fn line_to(&mut self, x: Fixed, y: Fixed) {
                self.0.push(Stroke::Line((x.to_f64(), y.to_f64())));
            }
            fn curve_to(&mut self, cx0: Fixed, cy0: Fixed, cx1: Fixed, cy1: Fixed, x: Fixed, y: Fixed) {
                let at = |x: Fixed, y: Fixed| (x.to_f64(), y.to_f64());
                self.0.push(Stroke::Cubic(vec![at(cx0, cy0), at(cx1, cy1), at(x, y)]));
            }
            fn close(&mut self) {}
        }
        let failed = |_| Broken("a charstring that cannot be read");
        let font = CffFontRef::new_cff(table, 0, None).map_err(failed)?;
        let gid = GlyphId::new(gid);
        let subfont = font.subfont(font.subfont_index(gid).ok_or(Broken("no such glyph"))?, &[]).map_err(failed)?;
        font.evaluate_charstring(&subfont, gid, &[], &mut Pen(out)).map_err(failed)?;
        Ok(())
    }
}

fn piecewise(v: f64, segments: &[(f64, f64)]) -> f64 {
    if segments.is_empty() {
        return v;
    }
    let mut below: Option<(f64, f64)> = None;
    let mut above: Option<(f64, f64)> = None;
    let mut exact = None;
    for &(from, to) in segments {
        if from == v {
            exact = Some(to);
        } else if from < v && below.is_none_or(|(k, _)| from >= k) {
            below = Some((from, to));
        } else if from > v && above.is_none_or(|(k, _)| from <= k) {
            above = Some((from, to));
        }
    }
    match (exact, below, above) {
        (Some(to), _, _) => to,
        (None, Some((a, va)), Some((b, vb))) => va + (vb - va) * (v - a) / (b - a),
        (None, Some((k, to)), None) | (None, None, Some((k, to))) => v + to - k,
        (None, None, None) => v,
    }
}

/// One contour of a `glyf` glyph as `Glyph.draw` gives it to a pen.
fn contour(mut points: Vec<Point>, flags: &[u8], out: &mut Vec<Stroke>) -> Result<()> {
    let middle = |a: Point, b: Point| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    let Some(first) = flags.iter().position(|f| f & ON != 0) else {
        if !flags.iter().all(|f| f & CUBIC != 0) {
            out.push(Stroke::Round(points));
            return Ok(());
        }
        let (Some(&last), Some(&head)) = (points.last(), points.first()) else { return Ok(()) };
        out.push(Stroke::Move(middle(last, head)));
        let mut pairs = points.as_chunks::<2>().0.iter().peekable();
        while let Some(&[p1, p2]) = pairs.next() {
            let next = pairs.peek().map_or(head, |&&[first, _]| first);
            out.push(Stroke::Cubic(vec![p1, p2, middle(p2, next)]));
        }
        return Ok(());
    };
    // so that the contour ends in a point on the curve
    let turn = first.saturating_add(1);
    points.rotate_left(turn);
    let mut flags = flags.to_vec();
    flags.rotate_left(turn);
    out.push(Stroke::Move(*points.last().ok_or(Broken("an empty contour"))?));
    let mut from = 0;
    while from < points.len() {
        let rest = points.get(from..).unwrap_or_default();
        let marks = flags.get(from..).unwrap_or_default();
        let next = marks.iter().position(|f| f & ON != 0).map(|at| at.saturating_add(1)).ok_or(Broken("an open contour"))?;
        let segment = rest.get(..next).unwrap_or_default();
        if let [only] = segment {
            // the last straight line is implied by closing
            if rest.len() > 1 {
                out.push(Stroke::Line(*only));
            }
        } else if marks.iter().take(next.saturating_sub(1)).any(|f| f & CUBIC != 0) {
            let (body, tail) = segment.split_at_checked(next.saturating_sub(3)).ok_or(Broken("a curve cut short"))?;
            for (i, &[p1, p2]) in body.as_chunks::<2>().0.iter().enumerate() {
                let Some(&p4) = segment.get(i.saturating_mul(2).saturating_add(2)) else { break };
                out.push(Stroke::Cubic(vec![p1, p2, middle(p2, p4)]));
            }
            out.push(Stroke::Cubic(tail.to_vec()));
        } else {
            out.push(Stroke::Quad(segment.to_vec()));
        }
        from = from.saturating_add(next);
    }
    Ok(())
}
