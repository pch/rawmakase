//! Faces as Metadata Working Group regions (`mwg-rs:Regions`), as Lightroom Classic,
//! digiKam, Picasa and others read and write them: a list of areas, each with a type
//! (`Face` here) and a name, as fractions of the image they apply to.
//!
//! MWG's guidelines (2.0, 5.9) apply regions to the image as stored: a photo whose
//! EXIF orientation turns it has its regions in the frame before the turn. RAWmakase
//! keeps faces upright, as the photo is shown, so [`to_stored`] and [`to_upright`]
//! turn an area between the two frames.
use crate::xml::ns::{MWG_RS, RDF, ST_AREA, ST_DIM};
use roxmltree::Node;

/// One face region: its name (empty when unnamed) and its area as `[x, y, w, h]`, the
/// centre and the size as fractions of the image's width and height.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub name: String,
    pub area: [f32; 4],
}

/// The face regions of the packet whose descriptions `descriptions` are: `None` when it
/// has none at all, so a sidecar without them leaves the file's. Areas in other units
/// than fractions and regions of other types (pets, barcodes, focus) are left out.
pub(crate) fn read(descriptions: &[Node<'_, '_>]) -> Option<Vec<Region>> {
    let regions = descriptions
        .iter()
        .find_map(|d| d.children().find(|c| c.has_tag_name((MWG_RS, "Regions"))))?;
    let list = regions
        .descendants()
        .find(|c| c.has_tag_name((MWG_RS, "RegionList")))?;
    let mut out = Vec::new();
    for li in list.descendants().filter(|c| c.has_tag_name((RDF, "li"))) {
        // Its fields straight in the item, or in a description inside it.
        let li = li
            .children()
            .find(|c| c.has_tag_name((RDF, "Description")))
            .unwrap_or(li);
        let field = |name: &str| -> Option<String> {
            li.attribute((MWG_RS, name))
                .map(str::to_string)
                .or_else(|| {
                    li.children()
                        .find(|c| c.has_tag_name((MWG_RS, name)))
                        .and_then(|c| c.text())
                        .map(str::to_string)
                })
                .map(|t| t.trim().to_string())
        };
        if field("Type").as_deref() != Some("Face") {
            continue;
        }
        let Some(area) = li.children().find(|c| c.has_tag_name((MWG_RS, "Area"))) else {
            continue;
        };
        let value = |name: &str| -> Option<String> {
            area.attribute((ST_AREA, name))
                .map(str::to_string)
                .or_else(|| {
                    area.children()
                        .find(|c| c.has_tag_name((ST_AREA, name)))
                        .and_then(|c| c.text())
                        .map(str::to_string)
                })
        };
        if value("unit").is_some_and(|u| u.trim() != "normalized") {
            continue;
        }
        let number = |name: &str| -> Option<f32> {
            value(name)?
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
        };
        let (Some(x), Some(y), Some(w), Some(h)) =
            (number("x"), number("y"), number("w"), number("h"))
        else {
            continue;
        };
        if w <= 0. || h <= 0. {
            continue;
        }
        out.push(Region {
            name: field("Name").unwrap_or_default(),
            area: [x, y, w, h],
        });
    }
    Some(out)
}

/// The `mwg-rs:Regions` element for `regions` of an image of `width × height` pixels
/// as stored, indented as a description's property, ready to go in a packet whose
/// description declares the `mwg-rs`, `stArea` and `stDim` namespaces
/// ([`NAMESPACES`]). Nothing when there are no regions.
pub fn element(regions: &[Region], width: u32, height: u32) -> String {
    if regions.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push_str("   <mwg-rs:Regions rdf:parseType=\"Resource\">\n");
    out.push_str(&format!(
        "    <mwg-rs:AppliedToDimensions stDim:w=\"{width}\" stDim:h=\"{height}\" stDim:unit=\"pixel\"/>\n"
    ));
    out.push_str("    <mwg-rs:RegionList>\n     <rdf:Bag>\n");
    for r in regions {
        let [x, y, w, h] = r.area;
        out.push_str("      <rdf:li rdf:parseType=\"Resource\">\n");
        out.push_str(&format!(
            "       <mwg-rs:Area stArea:x=\"{x:.6}\" stArea:y=\"{y:.6}\" stArea:w=\"{w:.6}\" stArea:h=\"{h:.6}\" stArea:unit=\"normalized\"/>\n"
        ));
        if !r.name.is_empty() {
            out.push_str(&format!(
                "       <mwg-rs:Name>{}</mwg-rs:Name>\n",
                crate::xml::escape_text(&r.name)
            ));
        }
        out.push_str("       <mwg-rs:Type>Face</mwg-rs:Type>\n      </rdf:li>\n");
    }
    out.push_str("     </rdf:Bag>\n    </mwg-rs:RegionList>\n   </mwg-rs:Regions>\n");
    out
}

/// The namespace declarations [`element`] needs.
pub const NAMESPACES: [(&str, &str); 3] =
    [("mwg-rs", MWG_RS), ("stArea", ST_AREA), ("stDim", ST_DIM)];

/// An area `[x, y, w, h]` (centre and size) upright, as a photo stored with EXIF
/// `orientation` (1 to 8; anything else as 1) shows it, turned to the stored frame.
pub fn to_stored(orientation: u8, area: [f32; 4]) -> [f32; 4] {
    let [x, y, w, h] = area;
    match orientation {
        2 => [1. - x, y, w, h],
        3 => [1. - x, 1. - y, w, h],
        4 => [x, 1. - y, w, h],
        5 => [y, x, h, w],
        6 => [y, 1. - x, h, w],
        7 => [1. - y, 1. - x, h, w],
        8 => [1. - y, x, h, w],
        _ => area,
    }
}

/// [`to_stored`] undone: a stored area as the photo shows it upright.
pub fn to_upright(orientation: u8, area: [f32; 4]) -> [f32; 4] {
    let [x, y, w, h] = area;
    match orientation {
        2 => [1. - x, y, w, h],
        3 => [1. - x, 1. - y, w, h],
        4 => [x, 1. - y, w, h],
        5 => [y, x, h, w],
        6 => [1. - y, x, h, w],
        7 => [1. - y, 1. - x, h, w],
        8 => [y, 1. - x, h, w],
        _ => area,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As digiKam and Lightroom write them, attributes and elements alike, with a pet
    /// and a pixel area left out.
    const SIDECAR: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
    xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#"
    xmlns:stDim="http://ns.adobe.com/xap/1.0/sType/Dimensions#">
   <mwg-rs:Regions rdf:parseType="Resource">
    <mwg-rs:AppliedToDimensions stDim:w="6000" stDim:h="4000" stDim:unit="pixel"/>
    <mwg-rs:RegionList>
     <rdf:Bag>
      <rdf:li>
       <rdf:Description mwg-rs:Name="Marie Curie" mwg-rs:Type="Face">
        <mwg-rs:Area stArea:x="0.307857" stArea:y="0.631548" stArea:w="0.198571" stArea:h="0.113095" stArea:unit="normalized"/>
       </rdf:Description>
      </rdf:li>
      <rdf:li rdf:parseType="Resource">
       <mwg-rs:Area rdf:parseType="Resource">
        <stArea:x>0.5</stArea:x><stArea:y>0.25</stArea:y><stArea:w>0.1</stArea:w><stArea:h>0.2</stArea:h>
        <stArea:unit>normalized</stArea:unit>
       </mwg-rs:Area>
       <mwg-rs:Type>Face</mwg-rs:Type>
      </rdf:li>
      <rdf:li rdf:parseType="Resource">
       <mwg-rs:Area stArea:x="0.1" stArea:y="0.1" stArea:w="0.1" stArea:h="0.1" stArea:unit="normalized"/>
       <mwg-rs:Name>Rex</mwg-rs:Name><mwg-rs:Type>Pet</mwg-rs:Type>
      </rdf:li>
      <rdf:li rdf:parseType="Resource">
       <mwg-rs:Area stArea:x="10" stArea:y="10" stArea:w="5" stArea:h="5" stArea:unit="pixel"/>
       <mwg-rs:Type>Face</mwg-rs:Type>
      </rdf:li>
     </rdf:Bag>
    </mwg-rs:RegionList>
   </mwg-rs:Regions>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    fn descriptions<'a, 'i>(doc: &'a roxmltree::Document<'i>) -> Vec<Node<'a, 'i>> {
        doc.descendants()
            .filter(|n| {
                n.has_tag_name((RDF, "Description"))
                    && n.parent().is_some_and(|p| p.has_tag_name((RDF, "RDF")))
            })
            .collect()
    }

    #[test]
    fn faces_are_read_as_other_applications_write_them() {
        let doc = roxmltree::Document::parse(SIDECAR).unwrap();
        let regions = read(&descriptions(&doc)).unwrap();
        assert_eq!(
            regions,
            [
                Region {
                    name: "Marie Curie".into(),
                    area: [0.307857, 0.631548, 0.198571, 0.113095],
                },
                Region {
                    name: String::new(),
                    area: [0.5, 0.25, 0.1, 0.2],
                },
            ]
        );
        let none = roxmltree::Document::parse(
            r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description/></rdf:RDF>"#,
        )
        .unwrap();
        assert_eq!(read(&descriptions(&none)), None);
    }

    #[test]
    fn faces_written_read_back() {
        let regions = vec![
            Region {
                name: "Ann & Bo".into(),
                area: [0.25, 0.5, 0.1, 0.15],
            },
            Region {
                name: String::new(),
                area: [0.75, 0.5, 0.1, 0.15],
            },
        ];
        let packet = format!(
            "<rdf:RDF xmlns:rdf=\"{RDF}\"><rdf:Description rdf:about=\"\" {}>\n{}</rdf:Description></rdf:RDF>",
            NAMESPACES
                .iter()
                .map(|(p, u)| format!("xmlns:{p}=\"{u}\""))
                .collect::<Vec<_>>()
                .join(" "),
            element(&regions, 6000, 4000)
        );
        let doc = roxmltree::Document::parse(&packet).unwrap();
        assert_eq!(read(&descriptions(&doc)).unwrap(), regions);
        assert!(element(&[], 1, 1).is_empty());
    }

    /// MWG regions are of the image as stored: a portrait turned a quarter clockwise
    /// (6) has its face, upright at the top left, at the bottom left of the stored image.
    #[test]
    fn areas_turn_between_the_stored_and_the_upright_frame() {
        let upright = [0.2, 0.1, 0.1, 0.05];
        assert_eq!(to_stored(6, upright), [0.1, 0.8, 0.05, 0.1]);
        for o in 0..=9 {
            let back = to_upright(o, to_stored(o, upright));
            for (a, b) in back.iter().zip(upright) {
                assert!((a - b).abs() < 1e-6, "orientation {o}: {back:?}");
            }
        }
    }
}
