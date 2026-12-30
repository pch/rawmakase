//! Reads descriptive metadata from an XMP packet: an XMP sidecar, a JPEG's or
//! TIFF's embedded XMP, or the XMP a Lightroom catalog keeps per photo.
//! Namespaces are matched by URI, in attribute and element forms. Lightroom's
//! and digiKam's properties are read as digiKam documents and writes them.
use crate::metadata::{Capture, LangAlt, Location, Value};
use crate::model::orientation::Orientation;
use crate::xml::ns::{DC, DIGIKAM, EXIF, IPTC_CORE, LR, PHOTOSHOP, RDF, TIFF, XML, XMP, XMP_DM};
use anyhow::{Result, ensure};
use roxmltree::Node;

/// What a packet holds. `None` is a field the packet does not have; an
/// explicitly empty one (an empty list or string) is `Value::Cleared`, or an
/// empty list of keywords.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Read {
    pub title: Option<Value<LangAlt>>,
    pub caption: Option<Value<LangAlt>>,
    pub copyright: Option<Value<LangAlt>>,
    pub creator: Option<Value<Vec<String>>>,
    /// Keyword paths, top first.
    pub keywords: Option<Vec<Vec<String>>>,
    pub rating: Option<i32>,
    pub label: Option<String>,
    /// Lightroom's flag: 1 picked, -1 rejected, 0 neither.
    pub flag: Option<i32>,
    pub capture: Option<Capture>,
    pub location: Option<Location>,
    /// Its headline and where it was taken, as IPTC names them; RAWmakase
    /// keeps none of them, but names files by them.
    pub place: Place,
    /// Its face regions (`mwg-rs:Regions`), in the frame of the image as stored.
    pub faces: Option<Vec<super::regions::Region>>,
    /// Explicit EXIF orientation (`tiff:Orientation`, 1–8), when present.
    pub orientation: Option<Orientation>,
}

/// A photo's IPTC headline and place names; each `None` when the packet
/// doesn't have it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub headline: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub sublocation: Option<String>,
}
impl Place {
    /// Each from `self`, else from `fallback`.
    fn or(self, fallback: Place) -> Place {
        Place {
            headline: self.headline.or(fallback.headline),
            city: self.city.or(fallback.city),
            state: self.state.or(fallback.state),
            country: self.country.or(fallback.country),
            sublocation: self.sublocation.or(fallback.sublocation),
        }
    }
}
impl Read {
    /// Each field from `self`, else from `fallback`: a sidecar over a file's
    /// embedded XMP. An explicitly empty field stays empty.
    pub fn or(self, fallback: Read) -> Read {
        Read {
            title: self.title.or(fallback.title),
            caption: self.caption.or(fallback.caption),
            copyright: self.copyright.or(fallback.copyright),
            creator: self.creator.or(fallback.creator),
            keywords: self.keywords.or(fallback.keywords),
            rating: self.rating.or(fallback.rating),
            label: self.label.or(fallback.label),
            flag: self.flag.or(fallback.flag),
            capture: self.capture.or(fallback.capture),
            location: self.location.or(fallback.location),
            place: self.place.or(fallback.place),
            faces: self.faces.or(fallback.faces),
            orientation: self.orientation.or(fallback.orientation),
        }
    }
}

/// A property of any top-level description, attribute or element.
enum Property<'a, 'i> {
    Attribute(&'a str),
    Element(Node<'a, 'i>),
}

struct Packet<'a, 'i> {
    descriptions: Vec<Node<'a, 'i>>,
}
impl<'a, 'i> Packet<'a, 'i> {
    fn get(&self, ns: &str, name: &str) -> Option<Property<'a, 'i>> {
        for d in &self.descriptions {
            if let Some(v) = d.attribute((ns, name)) {
                return Some(Property::Attribute(v));
            }
            if let Some(e) = d.children().find(|c| c.has_tag_name((ns, name))) {
                return Some(Property::Element(e));
            }
        }
        None
    }
    /// A simple value's text.
    fn text(&self, ns: &str, name: &str) -> Option<String> {
        match self.get(ns, name)? {
            Property::Attribute(v) => Some(v.trim().to_string()),
            Property::Element(e) => Some(
                e.attribute((RDF, "resource"))
                    .or_else(|| e.text())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            ),
        }
    }
    /// An array's items (Alt, Bag or Seq), with their languages; a simple
    /// value as one item.
    fn items(&self, ns: &str, name: &str) -> Option<Vec<(Option<String>, String)>> {
        Some(match self.get(ns, name)? {
            Property::Attribute(v) => one(v),
            Property::Element(e) => {
                let array = e.children().find(|c| {
                    c.is_element()
                        && c.tag_name().namespace() == Some(RDF)
                        && matches!(c.tag_name().name(), "Alt" | "Bag" | "Seq")
                });
                match array {
                    Some(array) => array
                        .children()
                        .filter(|c| c.has_tag_name((RDF, "li")))
                        .map(|li| {
                            (
                                li.attribute((XML, "lang")).map(String::from),
                                li.text().unwrap_or("").trim().to_string(),
                            )
                        })
                        .filter(|(_, t)| !t.is_empty())
                        .collect(),
                    None => one(e.text().unwrap_or("")),
                }
            }
        })
    }
    fn lang_alt(&self, ns: &str, name: &str) -> Option<Value<LangAlt>> {
        let items = self.items(ns, name)?;
        Some(if items.is_empty() {
            Value::Cleared
        } else {
            Value::Set(LangAlt(
                items
                    .into_iter()
                    .map(|(lang, text)| (lang.unwrap_or_else(|| "x-default".into()), text))
                    .collect(),
            ))
        })
    }
    fn list(&self, ns: &str, name: &str) -> Option<Vec<String>> {
        Some(self.items(ns, name)?.into_iter().map(|(_, t)| t).collect())
    }
}
fn one(text: &str) -> Vec<(Option<String>, String)> {
    let text = text.trim();
    if text.is_empty() {
        Vec::new()
    } else {
        vec![(None, text.to_string())]
    }
}

/// Reads `text`, an XMP packet or sidecar.
pub fn read(text: &str) -> Result<Read> {
    ensure!(text.len() < 16_000_000, "XMP is too large");
    let doc = roxmltree::Document::parse(text)?;
    let descriptions: Vec<Node> = doc
        .descendants()
        .filter(|n| {
            n.has_tag_name((RDF, "Description"))
                && n.parent().is_some_and(|p| p.has_tag_name((RDF, "RDF")))
        })
        .collect();
    ensure!(!descriptions.is_empty(), "No XMP description");
    let p = Packet { descriptions };
    Ok(Read {
        title: p.lang_alt(DC, "title"),
        caption: p.lang_alt(DC, "description"),
        copyright: p.lang_alt(DC, "rights"),
        creator: p.list(DC, "creator").map(|names| {
            if names.is_empty() {
                Value::Cleared
            } else {
                Value::Set(names)
            }
        }),
        keywords: keywords(&p),
        // An empty rating is no rating, not a missing one.
        rating: p.text(XMP, "Rating").and_then(|r| {
            if r.is_empty() {
                Some(0)
            } else {
                r.parse::<f64>()
                    .ok()
                    .filter(|r| r.is_finite())
                    .map(|r| (r.round() as i32).clamp(0, 5))
            }
        }),
        label: p.text(XMP, "Label").or_else(|| {
            p.text(DIGIKAM, "ColorLabel").and_then(|c| {
                // Empty: no label, as "0" is.
                if c.is_empty() {
                    Some(String::new())
                } else {
                    digikam_label(&c)
                }
            })
        }),
        flag: p
            .text(XMP_DM, "pick")
            .and_then(|f| xmp_dm_pick(&f))
            .or_else(|| {
                p.text(DIGIKAM, "PickLabel")
                    .and_then(|f| digikam_pick_label(&f))
            })
            .or_else(|| {
                // Adobe writes -1 for a rejected photo, in any spelling of
                // the number.
                let rating = p.text(XMP, "Rating")?.parse::<f64>().ok()?;
                (rating == -1.).then_some(-1)
            }),
        capture: [
            (EXIF, "DateTimeOriginal"),
            (PHOTOSHOP, "DateCreated"),
            (XMP, "CreateDate"),
        ]
        .into_iter()
        .find_map(|(ns, name)| capture(&p.text(ns, name)?)),
        location: location(&p),
        place: Place {
            headline: p.text(PHOTOSHOP, "Headline"),
            city: p.text(PHOTOSHOP, "City"),
            state: p.text(PHOTOSHOP, "State"),
            country: p.text(PHOTOSHOP, "Country"),
            sublocation: p.text(IPTC_CORE, "Location"),
        },
        faces: super::regions::read(&p.descriptions),
        orientation: p
            .text(TIFF, "Orientation")
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|&n| (1..=8).contains(&n))
            .map(Orientation::from_exif),
    })
}

/// Keywords, by Lightroom's paths where present, else digiKam's; then the
/// flat dc:subject names no path holds, as top-level keywords (a tool that
/// writes only dc:subject may have added them since). With neither path
/// property, dc:subject is the flat keywords.
fn keywords(p: &Packet) -> Option<Vec<Vec<String>>> {
    let split = |items: Vec<String>, separator: char| -> Vec<Vec<String>> {
        items
            .into_iter()
            .map(|i| {
                i.split(separator)
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty())
                    .collect::<Vec<_>>()
            })
            // A hierarchy deeper than the catalog reads back is left out.
            .filter(|path| !path.is_empty() && path.len() < 256)
            .collect()
    };
    let hierarchical = p
        .list(LR, "hierarchicalSubject")
        .map(|i| split(i, '|'))
        .or_else(|| p.list(DIGIKAM, "TagsList").map(|i| split(i, '/')));
    let subject = p.list(DC, "subject");
    match (hierarchical, subject) {
        (None, None) => None,
        (None, Some(flat)) => Some(flat.into_iter().map(|n| vec![n]).collect()),
        (Some(paths), subject) => {
            let mut paths = paths;
            for name in subject.unwrap_or_default() {
                let same = |n: &String| {
                    crate::metadata::keyword_name(n) == crate::metadata::keyword_name(&name)
                };
                if !paths.iter().flatten().any(same) {
                    paths.push(vec![name]);
                }
            }
            Some(paths)
        }
    }
}

/// Parses Lightroom Classic's `xmpDM:pick` value (`1` picked, `0` or empty
/// unflagged, `-1` rejected).
pub(super) fn xmp_dm_pick(text: &str) -> Option<i32> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    match text.parse::<i32>().ok()? {
        v @ -1..=1 => Some(v),
        _ => None,
    }
}

/// Maps digiKam's `digiKam:PickLabel` code to RAWmakase's flag (`1` picked,
/// `0` unflagged/pending/empty, `-1` rejected).
pub(super) fn digikam_pick_label(text: &str) -> Option<i32> {
    match text.trim() {
        "1" => Some(-1),
        "3" => Some(1),
        "" | "0" | "2" => Some(0),
        _ => None,
    }
}

/// digiKam's color labels by number, as Lightroom names its own.
fn digikam_label(number: &str) -> Option<String> {
    Some(
        match number {
            "0" => "",
            "1" => "Red",
            "2" => "Orange",
            "3" => "Yellow",
            "4" => "Green",
            "5" => "Blue",
            "6" => "Purple",
            "7" => "Gray",
            "8" => "Black",
            "9" => "White",
            _ => return None,
        }
        .to_string(),
    )
}

/// An XMP date ("2024-05-01T12:30:15.12+02:00") with its time; a date alone
/// is not a capture time.
pub(super) fn capture(text: &str) -> Option<Capture> {
    let text = text.trim();
    let (date, rest) = text.split_once('T')?;
    let date_ok = date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !date_ok {
        return None;
    }
    let (time, offset) = match rest.find(['Z', '+', '-']) {
        Some(at) => (&rest[..at], Some(&rest[at..])),
        None => (rest, None),
    };
    let (time, subsec) = match time.split_once('.') {
        Some((t, s)) => (t, Some(s)),
        None => (time, None),
    };
    let time = match time.len() {
        5 => format!("{time}:00"),
        8 => time.to_string(),
        _ => return None,
    };
    if !time.bytes().enumerate().all(|(i, b)| {
        if i == 2 || i == 5 {
            b == b':'
        } else {
            b.is_ascii_digit()
        }
    }) {
        return None;
    }
    let offset = match offset {
        Some("Z") => Some("+00:00".to_string()),
        Some(o) if o.len() == 6 && o.as_bytes()[3] == b':' => Some(o.to_string()),
        Some(_) => return None,
        None => None,
    };
    // A real day and time, not only their shape.
    let n = |s: &str| s.parse::<u32>().ok();
    let (year, month, day) = (n(&date[..4])?, n(&date[5..7])?, n(&date[8..10])?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    let (hour, minute, second) = (n(&time[..2])?, n(&time[3..5])?, n(&time[6..8])?);
    if day == 0 || day > days || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if let Some(o) = &offset
        && (n(&o[1..3])? * 60 + n(&o[4..6])? > 14 * 60 || n(&o[4..6])? > 59)
    {
        return None;
    }
    let captured = format!("{date}T{time}");
    // A date the catalog can sort by: never 0000-00-00.
    crate::exif::lightroom_time(&captured, None)?;
    // Subseconds that aren't digits make the whole date suspect.
    if subsec.is_some_and(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    Some(Capture {
        captured,
        subsec: subsec.map(String::from),
        offset,
    })
}

/// exif:GPSLatitude and GPSLongitude ("52,13.782N" or "52,13,46.92N"), with
/// exif:GPSAltitude ("1005/10") above or below sea level by GPSAltitudeRef.
fn location(p: &Packet) -> Option<Location> {
    // `positive` and `negative`: the axis's hemispheres, N/S or E/W.
    let coordinate = |text: String, positive: char, negative: char| -> Option<f64> {
        let text = text.trim();
        let hemisphere = text.chars().last()?.to_ascii_uppercase();
        let sign = if hemisphere == positive {
            1.
        } else if hemisphere == negative {
            -1.
        } else {
            return None;
        };
        let parts: Vec<f64> = text[..text.len() - 1]
            .split(',')
            .map(|n| n.trim().parse().ok())
            .collect::<Option<_>>()?;
        let minutes_ok = |m: f64| (0. ..60.).contains(&m);
        let value = match parts[..] {
            [d, m] if d >= 0. && minutes_ok(m) => d + m / 60.,
            [d, m, s] if d >= 0. && minutes_ok(m) && minutes_ok(s) => d + m / 60. + s / 3600.,
            _ => return None,
        };
        Some(sign * value)
    };
    let (lat, lon) = (p.text(EXIF, "GPSLatitude")?, p.text(EXIF, "GPSLongitude")?);
    // Both there and empty: the location was removed.
    if lat.is_empty() && lon.is_empty() {
        return Some(Location::Cleared);
    }
    let (lat, lon) = (coordinate(lat, 'N', 'S')?, coordinate(lon, 'E', 'W')?);
    if !(-90.0..=90.).contains(&lat) || !(-180.0..=180.).contains(&lon) {
        return None;
    }
    let alt = p.text(EXIF, "GPSAltitude").and_then(|a| {
        let value = match a.split_once('/') {
            Some((n, d)) => n.trim().parse::<f64>().ok()? / d.trim().parse::<f64>().ok()?,
            None => a.trim().parse().ok()?,
        };
        // Above sea level unless the reference says below; any other
        // reference leaves the altitude out.
        let below = match p.text(EXIF, "GPSAltitudeRef").as_deref() {
            None | Some("0") => false,
            Some("1") => true,
            Some(_) => return None,
        };
        // The magnitude only; the reference gives the side.
        (value.is_finite() && value >= 0.).then_some(if below { -value } else { value })
    });
    Some(Location::At { lat, lon, alt })
}

#[cfg(test)]
mod tests;
