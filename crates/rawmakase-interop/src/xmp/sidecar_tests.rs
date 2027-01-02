use super::*;
use crate::metadata::{Capture, Descriptive, LangAlt, Location, Value};
use crate::xmp::descriptive;
use crate::xmp::write::KeywordPath;

fn sample_metadata() -> SidecarMetadata {
    SidecarMetadata {
        creator_tool: "RAWmakase 0.12.0".into(),
        now: "2026-12-02T12:00:00Z".into(),
        rating: 4,
        flag: 1,
        label: "Blue".into(),
        keywords: vec![
            KeywordPath::all(vec!["Places".into(), "Europe".into(), "Lisbon".into()]),
            KeywordPath::all(vec!["Street".into()]),
        ],
        descriptive: Descriptive {
            title: Some(Value::Set(LangAlt(vec![
                ("x-default".into(), "Sunset Tram".into()),
                ("pt-PT".into(), "Elétrico ao Pôr do Sol".into()),
            ]))),
            caption: Some(Value::Set(LangAlt::new("Evening light on Tram 28"))),
            copyright: Some(Value::Set(LangAlt::new("© 2026 Photographer"))),
            creator: Some(Value::Set(vec![
                "Ada Lovelace".into(),
                "Grace Hopper".into(),
            ])),
            capture: Some(Capture {
                captured: "2026-05-01T18:30:15".into(),
                subsec: Some("42".into()),
                offset: Some("+01:00".into()),
            }),
            location: Some(Location::At {
                lat: 38.7139,
                lon: -9.1394,
                alt: Some(42.5),
            }),
        },
        develop: None,
    }
}

#[test]
fn fresh_sidecar_round_trips_through_descriptive_read() {
    let data = sample_metadata();
    let xml = write_new(&data);
    let read = descriptive::read(&xml).expect("valid XMP");
    assert_eq!(read.rating, Some(4));
    assert_eq!(read.flag, Some(1));
    assert_eq!(read.label.as_deref(), Some("Blue"));
    assert_eq!(read.title, data.descriptive.title);
    assert_eq!(read.caption, data.descriptive.caption);
    assert_eq!(read.copyright, data.descriptive.copyright);
    assert_eq!(read.creator, data.descriptive.creator);
    assert_eq!(read.capture, data.descriptive.capture);
    match (&read.location, &data.descriptive.location) {
        (
            Some(Location::At { lat, lon, alt }),
            Some(Location::At {
                lat: elat,
                lon: elon,
                alt: ealt,
            }),
        ) => {
            assert!((lat - elat).abs() < 1e-6);
            assert!((lon - elon).abs() < 1e-6);
            assert!((alt.unwrap() - ealt.unwrap()).abs() < 1e-2);
        }
        other => panic!("unexpected location: {other:?}"),
    }
    assert_eq!(
        read.keywords,
        Some(vec![
            vec!["Places".into(), "Europe".into(), "Lisbon".into()],
            vec!["Street".into()],
        ])
    );

    // Re-merging identical metadata is a no-op.
    let outcome = merge(&xml, &data, SidecarFields::ALL).unwrap();
    assert_eq!(outcome, MergeOutcome::Unchanged);
}

#[test]
fn field_scoped_merge_patches_only_requested_groups() {
    let existing = r#"<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmp:Rating="2"
    digiKam:PickLabel="0"
    digiKam:ColorLabel="0">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">DigiKam Title</rdf:li></rdf:Alt></dc:title>
   <dc:description><rdf:Alt><rdf:li xml:lang="x-default">DigiKam Caption</rdf:li></rdf:Alt></dc:description>
   <digiKam:TagsList><rdf:Seq><rdf:li>FromDigiKam</rdf:li></rdf:Seq></digiKam:TagsList>
   <lr:hierarchicalSubject><rdf:Bag><rdf:li>FromDigiKam</rdf:li></rdf:Bag></lr:hierarchicalSubject>
   <dc:subject><rdf:Bag><rdf:li>FromDigiKam</rdf:li></rdf:Bag></dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

    let data = SidecarMetadata {
        creator_tool: "RAWmakase 0.12.0".into(),
        now: "2026-12-02T12:00:00Z".into(),
        rating: 5,
        flag: 1,
        label: "Red".into(),
        keywords: vec![KeywordPath::all(vec!["CatalogOnly".into()])],
        descriptive: Descriptive {
            title: Some(Value::Set(LangAlt::new("Catalog Title"))),
            caption: Some(Value::Set(LangAlt::new("Catalog Caption"))),
            ..Default::default()
        },
        develop: None,
    };

    let MergeOutcome::Written(merged) = merge(existing, &data, SidecarFields::RATING).unwrap()
    else {
        panic!("expected Written");
    };
    let read = descriptive::read(&merged).unwrap();
    assert_eq!(read.rating, Some(5));
    // All non-RATING fields must remain digiKam's.
    assert_eq!(read.flag, Some(0));
    assert_eq!(read.label.as_deref(), Some(""));
    assert_eq!(read.title, Some(Value::Set(LangAlt::new("DigiKam Title"))));
    assert_eq!(
        read.caption,
        Some(Value::Set(LangAlt::new("DigiKam Caption")))
    );
    assert_eq!(read.keywords, Some(vec![vec!["FromDigiKam".into()]]));
}

#[test]
fn noop_short_circuits_on_normalized_equivalents() {
    let existing = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmlns:exif="http://ns.adobe.com/exif/1.0/"
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    xmlns:acdsee="http://ns.acdsee.com/iptc/1.0/"
    xmlns:MicrosoftPhoto="http://ns.microsoft.com/photo/1.0/"
    xmp:Rating="3"
    xmp:Label="Green"
    xmp:MetadataDate="2020-01-01T00:00:00Z"
    digiKam:PickLabel="2"
    digiKam:ColorLabel="4"
    exif:DateTimeOriginal="2024-05-01T12:30:15"
    photoshop:DateCreated="2024-05-01T12:30:15"
    xmp:CreateDate="2024-05-02T09:00:00"
    exif:GPSLatitude="52,13.782N"
    exif:GPSLongitude="13,24.300E"
    acdsee:categories="&lt;Categories&gt;&lt;Category Assigned=&quot;1&quot;&gt;OldMirror&lt;/Category&gt;&lt;/Categories&gt;">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Sunset</rdf:li></rdf:Alt></dc:title>
   <digiKam:TagsList><rdf:Seq><rdf:li>Travel</rdf:li></rdf:Seq></digiKam:TagsList>
   <lr:hierarchicalSubject><rdf:Bag><rdf:li>Travel</rdf:li></rdf:Bag></lr:hierarchicalSubject>
   <dc:subject><rdf:Bag><rdf:li>Travel</rdf:li></rdf:Bag></dc:subject>
   <MicrosoftPhoto:LastKeywordXMP><rdf:Bag><rdf:li>OldMirror</rdf:li></rdf:Bag></MicrosoftPhoto:LastKeywordXMP>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    let data = SidecarMetadata {
        creator_tool: "RAWmakase".into(),
        now: "2026-12-02T12:00:00Z".into(),
        rating: 3,
        // PickLabel="2" reads as flag 0 and must be preserved untouched.
        flag: 0,
        label: "Green  ".into(),
        keywords: vec![KeywordPath::all(vec!["Travel".into()])],
        descriptive: Descriptive {
            // Trailing whitespace normalized via descriptive::read.
            title: Some(Value::Set(LangAlt::new("Sunset   "))),
            capture: Some(Capture {
                captured: "2024-05-01T12:30:15".into(),
                subsec: None,
                offset: None,
            }),
            // 52 + 13.782/60 = 52.2297, 13 + 24.3/60 = 13.405.
            location: Some(Location::At {
                lat: 52.0 + 13.782 / 60.0,
                lon: 13.0 + 24.300 / 60.0,
                alt: None,
            }),
            ..Default::default()
        },
        develop: None,
    };

    // Unchanged keywords with mirror tags present must NOT trigger a rewrite!
    assert_eq!(
        merge(existing, &data, SidecarFields::ALL).unwrap(),
        MergeOutcome::Unchanged
    );
}

#[test]
fn bridge_negative_rating_rules() {
    let bridge_rejected = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmp:Rating="-1"/>
 </rdf:RDF>
</x:xmpmeta>"#;

    // 1. Preserved when flag == -1 && rating == 0 (even if RATING is in fields).
    let still_rejected = SidecarMetadata {
        rating: 0,
        flag: -1,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    assert_eq!(
        merge(bridge_rejected, &still_rejected, SidecarFields::RATING).unwrap(),
        MergeOutcome::Unchanged
    );

    // 2. Rewritten to "0" when un-rejected (flag == 0, rating == 0).
    let unrejected = SidecarMetadata {
        rating: 0,
        flag: 0,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(xml) =
        merge(bridge_rejected, &unrejected, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected rewrite on un-reject");
    };
    assert!(xml.contains("xmp:Rating=\"0\""), "{xml}");
    assert!(xml.contains("xmpDM:pick=\"0\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"0\""), "{xml}");
    let read = descriptive::read(&xml).unwrap();
    assert_eq!(read.rating, Some(0));
    assert_eq!(read.flag, Some(0));

    // 3. Rewritten to "0" when picked (flag == 1, rating == 0).
    let picked = SidecarMetadata {
        rating: 0,
        flag: 1,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(xml) = merge(bridge_rejected, &picked, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected rewrite on pick");
    };
    assert!(xml.contains("xmp:Rating=\"0\""), "{xml}");
    assert!(xml.contains("xmpDM:pick=\"1\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"3\""), "{xml}");
    let read = descriptive::read(&xml).unwrap();
    assert_eq!(read.rating, Some(0));
    assert_eq!(read.flag, Some(1));

    // 4. Rated 1..=5 while still rejected (mask RATING only): rewrites
    // xmp:Rating to "4" AND emits xmpDM:pick="-1" and digiKam:PickLabel="1"
    // so rejection stays in both Lightroom and digiKam.
    let rated_rejected = SidecarMetadata {
        rating: 4,
        flag: -1,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(xml) =
        merge(bridge_rejected, &rated_rejected, SidecarFields::RATING).unwrap()
    else {
        panic!("expected rewrite on rating rejected photo");
    };
    assert!(xml.contains("xmp:Rating=\"4\""), "{xml}");
    assert!(xml.contains("xmpDM:pick=\"-1\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"1\""), "{xml}");
    let read = descriptive::read(&xml).unwrap();
    assert_eq!(read.rating, Some(4));
    assert_eq!(read.flag, Some(-1));
}

#[test]
fn non_destructive_merge_preserves_foreign_namespaces_comments_and_multiple_descriptions() {
    let digikam_sidecar = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="XMP Core 4.4.0-Exiv2"
 xmlns:anc="http://example.com/ancestor/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <!-- preserved comment -->
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
    xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#"
    xmlns:stDim="http://ns.adobe.com/xap/1.0/sType/Dimensions#"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmlns:darktable="http://darktable.sf.net/"
    xmlns:Iptc4xmpCore="http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"
    xmlns:unused="http://example.com/unused/"
    xmlns:lr="http://example.com/custom-lr-collision/"
    xmp:CreatorTool="digiKam 9.2.0"
    xmp:ModifyDate="2025-01-01T10:00:00Z"
    xmp:Rating="1"
    crs:Exposure2012="+0.50"
    darktable:xmp_version="5"
    Iptc4xmpCore:Location="Alfama"
    anc:KeepMe="yes"
    lr:Custom="collide">
   <digiKam:ImageHistory>&lt;history version="1"/&gt;</digiKam:ImageHistory>
   <mwg-rs:Regions rdf:parseType="Resource">
    <mwg-rs:AppliedToDimensions stDim:w="6000" stDim:h="4000" stDim:unit="pixel"/>
    <mwg-rs:RegionList>
     <rdf:Bag>
      <rdf:li rdf:parseType="Resource">
       <mwg-rs:Name>Alice</mwg-rs:Name>
       <mwg-rs:Type>Face</mwg-rs:Type>
       <mwg-rs:Area stArea:x="0.5" stArea:y="0.4" stArea:w="0.1" stArea:h="0.1" stArea:unit="normalized"/>
      </rdf:li>
     </rdf:Bag>
    </mwg-rs:RegionList>
   </mwg-rs:Regions>
  </rdf:Description>
  <rdf:Description rdf:about=""
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    photoshop:City="Lisbon">
   <dc:subject><rdf:Bag><rdf:li>OldTag</rdf:li></rdf:Bag></dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    let data = SidecarMetadata {
        creator_tool: "RAWmakase 0.12.0".into(),
        now: "2026-12-02T12:00:00Z".into(),
        rating: 5,
        keywords: vec![KeywordPath::all(vec!["NewTag".into()])],
        ..Default::default()
    };

    let MergeOutcome::Written(merged) = merge(
        digikam_sidecar,
        &data,
        SidecarFields::RATING | SidecarFields::KEYWORDS,
    )
    .unwrap() else {
        panic!("expected Written");
    };

    // No outer <?xml?> or double <?xpacket?>.
    assert!(!merged.contains("<?xml "));
    assert_eq!(merged.matches("<?xpacket ").count(), 2);

    // Preserved foreign data, unused xmlns, comments, ModifyDate, CreatorTool, prefix collision.
    assert!(merged.contains("<!-- preserved comment -->"));
    assert!(merged.contains("xmlns:unused=\"http://example.com/unused/\""));
    assert!(merged.contains("crs:Exposure2012=\"+0.50\""));
    assert!(merged.contains("darktable:xmp_version=\"5\""));
    assert!(merged.contains("anc:KeepMe=\"yes\""));
    assert!(merged.contains("lr:Custom=\"collide\""));
    assert!(merged.contains("xmp:CreatorTool=\"digiKam 9.2.0\""));
    assert!(merged.contains("xmp:ModifyDate=\"2025-01-01T10:00:00Z\""));
    assert!(merged.contains("xmp:MetadataDate=\"2026-12-02T12:00:00Z\""));
    assert!(merged.contains("<mwg-rs:Name>Alice</mwg-rs:Name>"));
    assert!(merged.contains("rdf:parseType=\"Resource\""));
    assert!(merged.contains("digiKam:ImageHistory"));
    assert!(merged.contains("photoshop:City=\"Lisbon\""));
    assert!(merged.contains("Iptc4xmpCore:Location=\"Alfama\""));
    // OldTag stripped from second <rdf:Description> and replaced on primary.
    assert!(!merged.contains("OldTag"));

    let read = descriptive::read(&merged).unwrap();
    assert_eq!(read.rating, Some(5));
    assert_eq!(read.keywords, Some(vec![vec!["NewTag".into()]]));
    assert_eq!(read.place.city.as_deref(), Some("Lisbon"));
    assert_eq!(read.place.sublocation.as_deref(), Some("Alfama"));
}

#[test]
fn mirror_tags_stripped_only_when_primary_property_changes() {
    let existing = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
    xmlns:acdsee="http://ns.acdsee.com/iptc/1.0/"
    xmlns:MicrosoftPhoto="http://ns.microsoft.com/photo/1.0"
    xmlns:mediapro="http://ns.iview-multimedia.com/mediapro/1.0/"
    xmp:Rating="3"
    MicrosoftPhoto:Rating="50"
    acdsee:categories="stale">
   <digiKam:TagsList><rdf:Seq><rdf:li>Keep</rdf:li></rdf:Seq></digiKam:TagsList>
   <lr:hierarchicalSubject><rdf:Bag><rdf:li>Keep</rdf:li></rdf:Bag></lr:hierarchicalSubject>
   <dc:subject><rdf:Bag><rdf:li>Keep</rdf:li></rdf:Bag></dc:subject>
   <lr:HierarchicalSubject><rdf:Bag><rdf:li>Stale</rdf:li></rdf:Bag></lr:HierarchicalSubject>
   <MicrosoftPhoto:LastKeywordXMP><rdf:Bag><rdf:li>Stale</rdf:li></rdf:Bag></MicrosoftPhoto:LastKeywordXMP>
   <mediapro:CatalogSets><rdf:Bag><rdf:li>Stale</rdf:li></rdf:Bag></mediapro:CatalogSets>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    // Unchanged rating + keywords -> Unchanged (mirrors untouched).
    let same = SidecarMetadata {
        rating: 3,
        keywords: vec![KeywordPath::all(vec!["Keep".into()])],
        ..Default::default()
    };
    assert_eq!(
        merge(
            existing,
            &same,
            SidecarFields::RATING | SidecarFields::KEYWORDS
        )
        .unwrap(),
        MergeOutcome::Unchanged
    );

    // Changing keywords strips keyword mirrors, leaves MicrosoftPhoto:Rating alone.
    let changed_kw = SidecarMetadata {
        rating: 3,
        keywords: vec![],
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(xml) = merge(
        existing,
        &changed_kw,
        SidecarFields::RATING | SidecarFields::KEYWORDS,
    )
    .unwrap() else {
        panic!("expected Written");
    };
    assert!(!xml.contains("acdsee:categories"));
    assert!(!xml.contains("LastKeywordXMP"));
    assert!(!xml.contains("CatalogSets"));
    assert!(!xml.contains("HierarchicalSubject"));
    assert!(xml.contains("MicrosoftPhoto:Rating=\"50\""));

    // Changing rating strips MicrosoftPhoto:Rating.
    let changed_rating = SidecarMetadata {
        rating: 5,
        keywords: vec![KeywordPath::all(vec!["Keep".into()])],
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(xml) =
        merge(existing, &changed_rating, SidecarFields::RATING).unwrap()
    else {
        panic!("expected Written");
    };
    assert!(!xml.contains("MicrosoftPhoto:Rating"));
    assert!(xml.contains("acdsee:categories"));
}

#[test]
fn three_state_descriptive_and_capture_digitized_preservation() {
    let existing = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:exif="http://ns.adobe.com/exif/1.0/"
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    exif:DateTimeOriginal="2020-01-01T10:00:00"
    photoshop:DateCreated="2020-01-01T10:00:00"
    xmp:CreateDate="2020-06-15T08:00:00"
    exif:GPSLatitude="52,13.782N"
    exif:GPSLongitude="13,24.300E"
    exif:GPSAltitude="100/1"
    exif:GPSAltitudeRef="0">
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Keep Title</rdf:li></rdf:Alt></dc:title>
   <dc:description><rdf:Alt><rdf:li xml:lang="x-default">Old Caption</rdf:li></rdf:Alt></dc:description>
   <dc:creator><rdf:Seq><rdf:li>Old Creator</rdf:li></rdf:Seq></dc:creator>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    let data = SidecarMetadata {
        now: "2026-12-02T12:00:00Z".into(),
        descriptive: Descriptive {
            title: None, // untouched -> preserved
            caption: Some(Value::Cleared),
            creator: Some(Value::Cleared),
            capture: Some(Capture {
                captured: "2020-01-01T12:00:00".into(),
                subsec: None,
                offset: None,
            }),
            location: Some(Location::Cleared),
            ..Default::default()
        },
        ..Default::default()
    };

    let MergeOutcome::Written(xml) = merge(
        existing,
        &data,
        SidecarFields::TITLE
            | SidecarFields::CAPTION
            | SidecarFields::CREATOR
            | SidecarFields::CAPTURE
            | SidecarFields::LOCATION,
    )
    .unwrap() else {
        panic!("expected Written");
    };

    let read = descriptive::read(&xml).unwrap();
    assert_eq!(read.title, Some(Value::Set(LangAlt::new("Keep Title"))));
    assert_eq!(read.caption, Some(Value::Cleared));
    assert_eq!(read.creator, Some(Value::Cleared));
    assert_eq!(read.location, Some(Location::Cleared));
    assert_eq!(
        read.capture.as_ref().map(|c| c.captured.as_str()),
        Some("2020-01-01T12:00:00")
    );
    // photoshop:DateCreated matched old DateTimeOriginal so it updated;
    // xmp:CreateDate differed (scan digitized date) so it stayed!
    assert!(xml.contains("photoshop:DateCreated=\"2020-01-01T12:00:00\""));
    assert!(xml.contains("xmp:CreateDate=\"2020-06-15T08:00:00\""));
    assert!(!xml.contains("GPSAltitude"));

    // REVERT_* strips descriptive properties when reverted back to None, while
    // SidecarFields::ALL without REVERT_* still preserves untouched values.
    let reverted_data = SidecarMetadata {
        now: "2026-12-02T12:05:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(reverted_xml) = merge(
        &xml,
        &reverted_data,
        SidecarFields::CAPTURE
            | SidecarFields::REVERT_CAPTURE
            | SidecarFields::LOCATION
            | SidecarFields::REVERT_LOCATION,
    )
    .unwrap() else {
        panic!("expected Written on revert");
    };
    let read_reverted = descriptive::read(&reverted_xml).unwrap();
    assert_eq!(read_reverted.capture, None);
    assert_eq!(read_reverted.location, None);
    assert_eq!(
        read_reverted.title,
        Some(Value::Set(LangAlt::new("Keep Title")))
    );
    // Reverting again when already absent is a no-op.
    assert_eq!(
        merge(
            &reverted_xml,
            &reverted_data,
            SidecarFields::CAPTURE
                | SidecarFields::REVERT_CAPTURE
                | SidecarFields::LOCATION
                | SidecarFields::REVERT_LOCATION,
        )
        .unwrap(),
        MergeOutcome::Unchanged
    );
}

#[test]
fn bridge_negative_rating_with_contradicting_pick_label_updates_on_reject() {
    let existing = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmp:Rating="-1"
    digiKam:PickLabel="0"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let reject = SidecarMetadata {
        rating: 0,
        flag: -1,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(xml) = merge(existing, &reject, SidecarFields::FLAG).unwrap() else {
        panic!("expected PickLabel rewrite when existing PickLabel contradicts rejection");
    };
    assert!(xml.contains("xmp:Rating=\"-1\""), "{xml}");
    assert!(xml.contains("xmpDM:pick=\"-1\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"1\""), "{xml}");
    assert_eq!(descriptive::read(&xml).unwrap().flag, Some(-1));
    // Re-merging when both representations already agree is a no-op.
    assert_eq!(
        merge(&xml, &reject, SidecarFields::FLAG).unwrap(),
        MergeOutcome::Unchanged
    );

    // Bridge negative rating with only digiKam:PickLabel="1" still adds
    // xmpDM:pick="-1" when FLAG is saved, while preserving xmp:Rating="-1".
    let digikam_only = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmp:Rating="-1"
    digiKam:PickLabel="1"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(upgraded) =
        merge(digikam_only, &reject, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected xmpDM:pick addition for rejected Bridge/digiKam sidecar");
    };
    assert!(upgraded.contains("xmp:Rating=\"-1\""), "{upgraded}");
    assert!(upgraded.contains("xmpDM:pick=\"-1\""), "{upgraded}");
    assert!(upgraded.contains("digiKam:PickLabel=\"1\""), "{upgraded}");

    // Bridge negative rating with contradicting xmpDM:pick="0" rewrites both.
    let lr_contradicting = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmp:Rating="-1"
    xmpDM:pick="0"
    digiKam:PickLabel="1"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(fixed) =
        merge(lr_contradicting, &reject, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected rewrite when xmpDM:pick contradicts rejection");
    };
    assert!(fixed.contains("xmp:Rating=\"-1\""), "{fixed}");
    assert!(fixed.contains("xmpDM:pick=\"-1\""), "{fixed}");
    assert!(fixed.contains("digiKam:PickLabel=\"1\""), "{fixed}");
}

#[test]
fn utf16_style_xml_header_stripped_and_invalid_inputs_rejected() {
    let utf16_header = r#"<?xml version="1.0" encoding="UTF-16"?>
<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="1"/>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

    let data = SidecarMetadata {
        rating: 4,
        now: "2026-12-02T12:00:00Z".into(),
        ..Default::default()
    };
    let MergeOutcome::Written(xml) = merge(utf16_header, &data, SidecarFields::RATING).unwrap()
    else {
        panic!("expected Written");
    };
    assert!(!xml.contains("UTF-16"));
    assert!(!xml.contains("<?xml"));
    assert_eq!(xml.matches("<?xpacket ").count(), 2);

    // Malformed XML rejected.
    assert!(merge("<x:xmpmeta><unclosed>", &data, SidecarFields::ALL).is_err());
    // XML without <rdf:Description> rejected.
    assert!(merge("<root/>", &data, SidecarFields::ALL).is_err());
    // Oversized input rejected.
    let huge = " ".repeat(MAX_SIDECAR_BYTES + 1);
    assert!(merge(&huge, &data, SidecarFields::ALL).is_err());
}

#[test]
fn non_exported_keywords_and_slashes_in_names() {
    let data = SidecarMetadata {
        keywords: vec![
            KeywordPath {
                path: vec!["Private".into(), "Secret".into()],
                exported: vec![false, false],
            },
            KeywordPath {
                path: vec!["Container".into(), "Public".into()],
                exported: vec![false, true],
            },
            KeywordPath::all(vec!["A/B".into()]),
        ],
        ..Default::default()
    };
    let xml = write_new(&data);
    assert!(!xml.contains("Private"));
    assert!(!xml.contains("Secret"));
    assert!(!xml.contains("Container"));
    assert!(xml.contains("<rdf:li>Public</rdf:li>"));
    // "A/B" goes into dc:subject and lr:hierarchicalSubject, omitted from digiKam:TagsList.
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let descs: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name((RDF, "Description")))
        .collect();
    assert_eq!(
        raw_list(&descs, DIGIKAM, "TagsList"),
        Some(vec!["Public".into()])
    );
    assert_eq!(
        raw_list(&descs, LR, "hierarchicalSubject"),
        Some(vec!["Public".into(), "A/B".into()])
    );
    assert_eq!(
        raw_list(&descs, DC, "subject"),
        Some(vec!["Public".into(), "A/B".into()])
    );
}

#[test]
fn develop_orientation_and_crop_round_trip_all_128_combinations() {
    use crate::camera_data::Metadata;
    use crate::model::orientation::Orientation;
    use crate::model::recipe::Recipe;
    use std::path::Path;

    let mut m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };

    for flip in 0..8 {
        m.flip = flip;
        let source = Orientation::source(&m);
        let base = Recipe::with_profiles(&m, &[]);
        for rotation in 0..4u8 {
            for flip_x in [false, true] {
                for flip_y in [false, true] {
                    let mut recipe = base.clone();
                    recipe.exposure = 0.75;
                    recipe.contrast = 0.25;
                    recipe.rotation = rotation;
                    recipe.flip_x = flip_x;
                    recipe.flip_y = flip_y;
                    recipe.crop = [0.12, 0.18, 0.74, 0.86];
                    recipe.straighten = 4.25;

                    let dev = crate::xmp::write::sidecar_develop(&recipe, &m, "IMG_0001.ARW", None);
                    let data = SidecarMetadata {
                        creator_tool: "RAWmakase 0.14.0".into(),
                        now: "2026-12-25T12:00:00Z".into(),
                        develop: Some(DevelopAction::Settings(dev)),
                        ..Default::default()
                    };
                    let xml = write_new(&data);

                    // Unchanged check on immediate re-merge.
                    assert_eq!(
                        merge(&xml, &data, SidecarFields::ALL_WITH_DEVELOP).unwrap(),
                        MergeOutcome::Unchanged,
                        "flip={flip} rot={rotation} fx={flip_x} fy={flip_y}"
                    );

                    // Read back orientation + develop settings.
                    let desc = descriptive::read(&xml).unwrap();
                    let want_orient = source.with_recipe(&recipe);
                    assert_eq!(
                        desc.orientation,
                        Some(want_orient),
                        "flip={flip} rot={rotation} fx={flip_x} fy={flip_y}"
                    );
                    assert!(matches!(
                        crate::xmp::extract_develop_xmp(&xml).unwrap(),
                        crate::xmp::DevelopXmp::Present(_)
                    ));
                    let preset =
                        crate::xmp::parse_photo_settings(Path::new("sidecar.xmp"), &xml).unwrap();
                    let mut back = preset
                        .apply(
                            &base,
                            &m,
                            &[],
                            None,
                            &crate::lens::lensfun::installed::Handle::none(),
                        )
                        .unwrap();
                    crate::edits::orient(&mut back, &m, desc.orientation);

                    assert_eq!(
                        source.with_recipe(&back),
                        want_orient,
                        "displayed orientation mismatch: flip={flip} rot={rotation} fx={flip_x} fy={flip_y}"
                    );
                    assert!(
                        (back.exposure - recipe.exposure).abs() < 1e-3,
                        "exposure: {} vs {}",
                        back.exposure,
                        recipe.exposure
                    );
                    assert!(
                        (back.straighten - recipe.straighten).abs() < 0.02,
                        "straighten flip={flip} rot={rotation} fx={flip_x} fy={flip_y}: got {} want {}",
                        back.straighten,
                        recipe.straighten
                    );
                    for (g, w) in back.crop.iter().zip(recipe.crop) {
                        assert!(
                            (g - w).abs() < 3e-4,
                            "crop flip={flip} rot={rotation} fx={flip_x} fy={flip_y}: got {:?} want {:?}",
                            back.crop,
                            recipe.crop
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn develop_local_edits_round_trip_and_skip_ai_only_items() {
    use crate::camera_data::Metadata;
    use crate::color::curve::ToneCurve;
    use crate::model::masks::{
        BitmapMask, BrushStroke, ColorSample, LocalAdjust, LocalCurves, MaskComponent, MaskGroup,
        MaskOp, MaskShape,
    };
    use crate::model::recipe::Recipe;
    use crate::model::red_eye::{EyeKind, RedEyeOp};
    use crate::model::retouch::{RetouchMode, RetouchOp, RetouchPatch, RetouchShape};
    use std::path::Path;
    use std::sync::Arc;

    for flip in [0, 3, 5, 6] {
        let m = Metadata {
            width: 3000,
            height: 2000,
            flip,
            wb: [2., 1., 1.5],
            daylight_wb: [2., 1., 1.5],
            ..Default::default()
        };
        let base = Recipe::with_profiles(&m, &[]);
        let mut recipe = base.clone();
        recipe.exposure = -0.5;
        recipe.retouch = vec![
            RetouchOp {
                mode: RetouchMode::Heal,
                shape: RetouchShape::Spot {
                    center: [0.3, 0.4],
                    radius: 0.025,
                },
                feather: 0.35,
                opacity: 0.85,
                offset: [0.05, -0.04],
                patch: None,
            },
            RetouchOp {
                mode: RetouchMode::Clone,
                shape: RetouchShape::Brush {
                    points: Arc::from([[0.6, 0.3], [0.64, 0.32], [0.68, 0.35]]),
                    radius: 0.015,
                },
                feather: 0.2,
                opacity: 1.0,
                offset: [-0.08, 0.06],
                patch: None,
            },
            // AI Generate spot must be skipped cleanly.
            RetouchOp {
                mode: RetouchMode::Generate,
                shape: RetouchShape::Spot {
                    center: [0.5, 0.5],
                    radius: 0.04,
                },
                feather: 0.5,
                opacity: 1.0,
                offset: [0.0, 0.0],
                patch: Some(RetouchPatch {
                    id: "deadbeef".into(),
                    width: 16,
                    height: 16,
                    rect: [0.4, 0.4, 0.6, 0.6],
                    generator: "ext/gen".into(),
                    model: "m".into(),
                    ai_denoise: false,
                    summary: None,
                }),
            },
        ];
        recipe.red_eye = vec![
            RedEyeOp {
                kind: EyeKind::Red,
                center: [0.42, 0.36],
                radius: [0.015, 0.02],
                correlation: 0.15,
                pupil_size: 0.6,
                darken: 0.7,
            },
            RedEyeOp {
                kind: EyeKind::Pet {
                    catchlight: Some([0.2, -0.15]),
                },
                center: [0.58, 0.36],
                radius: [0.018, 0.022],
                correlation: -0.2,
                pupil_size: 0.55,
                darken: 0.8,
            },
        ]
        .into();

        let mut local_adj = LocalAdjust {
            exposure: 1.2,
            contrast: 0.3,
            temperature: 0.2,
            saturation: -0.25,
            hue: 36.0,
            color: [0.25, 0.4],
            ..Default::default()
        };
        local_adj.grading.shadows = [0.5, 0.3, 0.1];
        local_adj.grading.blending = 0.65;
        local_adj.grading.balance = -0.2;
        let mut local_curves = LocalCurves {
            master: ToneCurve {
                points: vec![[0., 0.], [0.5, 0.6], [1., 1.]],
                smooth: true,
                natural: true,
            },
            channels: Default::default(),
            refine_saturation: 0.8,
        };
        // Two points nearer than a step of the file's.
        local_curves.channels[0].points = vec![[0., 0.], [0.5, 0.4], [0.5005, 0.6], [1., 1.]];
        recipe.masks = vec![
            MaskGroup {
                name: "Sky & Radial".into(),
                amount: 1.25,
                hidden: false,
                invert: false,
                adjust: local_adj,
                curves: local_curves,
                components: vec![
                    MaskComponent {
                        op: MaskOp::Add,
                        invert: false,
                        opacity: 1.0,
                        invert_after: false,
                        shape: MaskShape::Linear {
                            from: [0.5, 0.1],
                            to: [0.5, 0.55],
                        },
                    },
                    MaskComponent {
                        op: MaskOp::Subtract,
                        invert: true,
                        opacity: 1.0,
                        invert_after: false,
                        shape: MaskShape::Radial {
                            center: [0.45, 0.35],
                            radii: [0.2, 0.12],
                            angle: 28.5,
                            feather: 0.45,
                        },
                    },
                    MaskComponent {
                        op: MaskOp::Intersect,
                        invert: false,
                        opacity: 1.0,
                        invert_after: false,
                        shape: MaskShape::LuminanceRange {
                            low: 0.3,
                            high: 0.85,
                            falloff: [0.1, 0.08],
                        },
                    },
                ],
                ..Default::default()
            },
            MaskGroup {
                name: "Brush Mask".into(),
                amount: 0.9,
                hidden: true,
                invert: true,
                adjust: LocalAdjust {
                    clarity: 0.4,
                    ..Default::default()
                },
                components: vec![MaskComponent {
                    op: MaskOp::Add,
                    invert: false,
                    opacity: 1.0,
                    invert_after: false,
                    shape: MaskShape::Brush {
                        strokes: vec![
                            BrushStroke {
                                points: Arc::from([[0.2, 0.7], [0.25, 0.72]]),
                                radius: 0.04,
                                feather: 0.6,
                                flow: 0.75,
                                density: 0.8,
                                erase: false,
                                auto_mask: false,
                            },
                            BrushStroke {
                                points: Arc::from([[0.22, 0.71]]),
                                radius: 0.03,
                                feather: 0.5,
                                flow: 1.0,
                                density: 1.0,
                                erase: true,
                                auto_mask: false,
                            },
                        ],
                    },
                }],
                ..Default::default()
            },
            // AI-only & ColorRange-only group skipped cleanly.
            MaskGroup {
                name: "Subject AI".into(),
                components: vec![
                    MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                        id: "0000000000000000".into(),
                        width: 4,
                        height: 4,
                        sampling: 1,
                        source: None,
                    })),
                    MaskComponent::new(MaskShape::ColorRange {
                        samples: vec![ColorSample::Point([0.5, 0.1, -0.1])],
                        amount: 0.5,
                    }),
                ],
                ..Default::default()
            },
        ];

        let dev = crate::xmp::write::sidecar_develop(&recipe, &m, "LOCAL.ARW", None);
        let data = SidecarMetadata {
            creator_tool: "RAWmakase 0.14.0".into(),
            now: "2026-12-25T12:00:00Z".into(),
            develop: Some(DevelopAction::Settings(dev)),
            ..Default::default()
        };
        let xml = write_new(&data);

        // Deterministic SyncIDs: immediate re-merge is a no-op.
        assert_eq!(
            merge(&xml, &data, SidecarFields::ALL_WITH_DEVELOP).unwrap(),
            MergeOutcome::Unchanged,
            "flip={flip}"
        );

        let preset = crate::xmp::parse_photo_settings(Path::new("local.xmp"), &xml).unwrap();
        let back = preset
            .apply(
                &base,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .unwrap();

        // Retouch: 2 spots (Generate skipped).
        assert_eq!(back.retouch.len(), 2, "flip={flip}");
        assert_eq!(back.retouch[0].mode, RetouchMode::Heal);
        assert_eq!(back.retouch[1].mode, RetouchMode::Clone);
        for (a, b) in back.retouch[0].offset.iter().zip(recipe.retouch[0].offset) {
            assert!((a - b).abs() < 1e-4, "flip={flip}: {a} vs {b}");
        }

        // Red Eye: both Red and Pet with catchlight preserved.
        assert_eq!(back.red_eye.len(), 2, "flip={flip}");
        assert_eq!(back.red_eye[0].kind, EyeKind::Red);
        assert!((back.red_eye[0].correlation - 0.15).abs() < 1e-4);
        match back.red_eye[1].kind {
            EyeKind::Pet {
                catchlight: Some(c),
            } => {
                assert!((c[0] - 0.2).abs() < 1e-3, "flip={flip}: {c:?}");
                assert!((c[1] - (-0.15)).abs() < 1e-3, "flip={flip}: {c:?}");
            }
            other => panic!("flip={flip}: unexpected pet eye {other:?}"),
        }

        // Masks: 2 procedural groups (AI/ColorRange-only group skipped).
        assert_eq!(back.masks.len(), 2, "flip={flip}");
        let g0 = &back.masks[0];
        assert_eq!(g0.name, "Sky & Radial");
        assert!((g0.amount - 1.25).abs() < 1e-4);
        assert!(!g0.hidden);
        assert!((g0.adjust.exposure - 1.2).abs() < 1e-3);
        assert!((g0.adjust.hue - 36.0).abs() < 1e-2);
        assert!((g0.adjust.grading.shadows[0] - 0.5).abs() < 1e-3);
        assert!((g0.adjust.grading.blending - 0.65).abs() < 1e-3);
        assert!((g0.curves.refine_saturation - 0.8).abs() < 1e-3);
        assert_eq!(g0.curves.master.points.len(), 3);
        assert_eq!(g0.curves.channels[0].points.len(), 4);
        assert_eq!(g0.components.len(), 3);
        match &g0.components[1].shape {
            MaskShape::Radial {
                center,
                radii,
                angle,
                feather,
            } => {
                assert!((center[0] - 0.45).abs() < 1e-4);
                assert!((center[1] - 0.35).abs() < 1e-4);
                assert!((radii[0] - 0.2).abs() < 1e-4);
                assert!((radii[1] - 0.12).abs() < 1e-4);
                assert!((angle - 28.5).abs() < 1e-2, "flip={flip}: angle={angle}");
                assert!((feather - 0.45).abs() < 1e-4);
                assert!(g0.components[1].invert);
                assert_eq!(g0.components[1].op, MaskOp::Subtract);
            }
            other => panic!("unexpected radial: {other:?}"),
        }

        let g1 = &back.masks[1];
        assert_eq!(g1.name, "Brush Mask");
        assert!(g1.hidden);
        // Group inversion folded into single Brush component's `invert`.
        assert!(g1.components[0].invert);
        match &g1.components[0].shape {
            MaskShape::Brush { strokes } => {
                assert_eq!(strokes.len(), 2);
                assert!(!strokes[0].erase);
                assert!(strokes[1].erase);
            }
            other => panic!("unexpected brush: {other:?}"),
        }
    }
}

#[test]
fn develop_merge_preserves_foreign_tags_reuses_custom_prefix_and_clears_cleanly() {
    use crate::camera_data::Metadata;
    use crate::model::recipe::Recipe;

    let foreign = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <!-- keep comment -->
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:acr="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmlns:darktable="http://darktable.sf.net/"
    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
    xmp:Rating="4"
    tiff:Orientation="1"
    darktable:xmp_version="5"
    acr:Brightness="+50"
    acr:Exposure2012="-1.00">
   <acr:RetouchAreas><rdf:Seq><rdf:li>stale</rdf:li></rdf:Seq></acr:RetouchAreas>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let mut recipe = Recipe::with_profiles(&m, &[]);
    recipe.exposure = 1.25;
    recipe.rotation = 1;

    let dev = crate::xmp::write::sidecar_develop(&recipe, &m, "TEST.ARW", None);
    let data = SidecarMetadata {
        now: "2026-12-25T12:00:00Z".into(),
        rating: 4,
        develop: Some(DevelopAction::Settings(dev)),
        ..Default::default()
    };

    // Merging DEVELOP replaces stale acr: keys using existing `acr` prefix while
    // keeping darktable, rating, and XML comments intact.
    let MergeOutcome::Written(merged) = merge(foreign, &data, SidecarFields::DEVELOP).unwrap()
    else {
        panic!("expected Written");
    };
    assert!(merged.contains("<!-- keep comment -->"));
    assert!(merged.contains("darktable:xmp_version=\"5\""));
    assert!(merged.contains("xmp:Rating=\"4\""));
    assert!(merged.contains("acr:Exposure2012=\"+1.25\""));
    assert!(merged.contains("acr:AlreadyApplied=\"False\""));
    assert!(merged.contains("tiff:Orientation=\"6\""));
    assert!(!merged.contains("Brightness"));
    assert!(!merged.contains("RetouchAreas"));

    // Updating rating alone leaves `acr:*` and `tiff:Orientation` untouched.
    let rating_only = SidecarMetadata {
        now: "2026-12-25T12:01:00Z".into(),
        rating: 5,
        ..Default::default()
    };
    let MergeOutcome::Written(after_rating) =
        merge(&merged, &rating_only, SidecarFields::RATING).unwrap()
    else {
        panic!("expected Written");
    };
    assert!(after_rating.contains("acr:Exposure2012=\"+1.25\""));
    assert!(after_rating.contains("tiff:Orientation=\"6\""));
    assert!(after_rating.contains("xmp:Rating=\"5\""));

    // Clearing Develop strips all crs/rawmakase/orientation and marks HasSettings="False".
    let cleared = SidecarMetadata {
        now: "2026-12-25T12:02:00Z".into(),
        develop: Some(DevelopAction::Cleared { orientation: None }),
        ..Default::default()
    };
    let MergeOutcome::Written(after_clear) = merge(
        &after_rating,
        &cleared,
        SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP,
    )
    .unwrap() else {
        panic!("expected Written on clear");
    };
    assert!(after_clear.contains("darktable:xmp_version=\"5\""));
    assert!(after_clear.contains("xmp:Rating=\"5\""));
    assert!(!after_clear.contains("Exposure2012"));
    assert!(!after_clear.contains("tiff:Orientation"));
    assert_eq!(
        crate::xmp::extract_develop_xmp(&after_clear).unwrap(),
        crate::xmp::DevelopXmp::Suppressed
    );

    // Clearing again is a no-op.
    assert_eq!(
        merge(
            &after_clear,
            &cleared,
            SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP,
        )
        .unwrap(),
        MergeOutcome::Unchanged
    );

    // Clearing on a foreign sidecar with tiff:Orientation alone (no crs:*) is a
    // no-op and preserves the other app's orientation.
    let digikam_orient_only = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
    xmp:Rating="3"
    tiff:Orientation="6"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    assert_eq!(
        merge(
            digikam_orient_only,
            &cleared,
            SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP,
        )
        .unwrap(),
        MergeOutcome::Unchanged
    );

    // Clearing on Lightroom Classic's unedited HasSettings="False" sidecar, a
    // metadata-only crs:* sidecar, or an AlreadyApplied="True" sidecar is also
    // a no-op so manual Cmd+S never strips or rewrites them.
    for untouched in [
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="17.2"
    crs:ProcessVersion="15.4"
    crs:WhiteBalance="As Shot"
    crs:HasSettings="False"
    crs:AlreadyApplied="False"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="17.2"
    crs:RawFileName="IMG_0001.ARW"/>
 </rdf:RDF>
</x:xmpmeta>"#,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:AlreadyApplied="True"
    crs:Exposure2012="+1.00"/>
 </rdf:RDF>
</x:xmpmeta>"#,
    ] {
        assert_eq!(
            merge(
                untouched,
                &cleared,
                SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP,
            )
            .unwrap(),
            MergeOutcome::Unchanged,
            "expected untouched sidecar to stay unchanged: {untouched}"
        );
    }

    // Clearing with a surviving orientation override strips crs:* while keeping
    // the target photo's tiff:Orientation (and stays idempotent on repeat).
    let cleared_keep_orient = SidecarMetadata {
        now: "2026-12-25T12:03:00Z".into(),
        develop: Some(DevelopAction::Cleared {
            orientation: Some(8),
        }),
        ..Default::default()
    };
    let MergeOutcome::Written(after_clear_orient) = merge(
        &after_rating,
        &cleared_keep_orient,
        SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP,
    )
    .unwrap() else {
        panic!("expected Written on clear with surviving orientation");
    };
    assert!(!after_clear_orient.contains("Exposure2012"));
    assert!(after_clear_orient.contains("tiff:Orientation=\"8\""));
    assert_eq!(
        crate::xmp::extract_develop_xmp(&after_clear_orient).unwrap(),
        crate::xmp::DevelopXmp::Suppressed
    );
    assert_eq!(
        merge(
            &after_clear_orient,
            &cleared_keep_orient,
            SidecarFields::DEVELOP | SidecarFields::REVERT_DEVELOP,
        )
        .unwrap(),
        MergeOutcome::Unchanged
    );
}

/// An Entire Image component goes to a sidecar as the luminance range over
/// every tone Camera Raw reads, marked so it comes back as itself. Without the
/// mark, or once narrowed in Lightroom, it is the range it says; a full
/// luminance range of the user's own stays one.
#[test]
fn entire_image_masks_round_trip_as_a_marked_full_luminance_range() {
    use crate::camera_data::Metadata;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskOp, MaskShape};
    use crate::model::recipe::Recipe;
    use std::path::Path;

    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let base = Recipe::with_profiles(&m, &[]);
    let full_range = MaskShape::LuminanceRange {
        low: 0.,
        high: 1.,
        falloff: [0.; 2],
    };
    let mut recipe = base.clone();
    recipe.masks = vec![
        MaskGroup {
            name: "Look".into(),
            amount: 0.5,
            adjust: LocalAdjust {
                contrast: 0.25,
                ..Default::default()
            },
            components: vec![
                MaskComponent::new(MaskShape::EntireImage),
                MaskComponent {
                    op: MaskOp::Subtract,
                    ..MaskComponent::new(MaskShape::Linear {
                        from: [0.5, 0.1],
                        to: [0.5, 0.4],
                    })
                },
            ],
            ..Default::default()
        },
        MaskGroup {
            name: "Nothing".into(),
            invert: true,
            components: vec![MaskComponent::new(MaskShape::EntireImage)],
            ..Default::default()
        },
        MaskGroup {
            name: "Range".into(),
            components: vec![MaskComponent::new(full_range.clone())],
            ..Default::default()
        },
    ];
    let data = SidecarMetadata {
        creator_tool: "RAWmakase 0.14.0".into(),
        now: "2026-12-25T12:00:00Z".into(),
        develop: Some(DevelopAction::Settings(crate::xmp::write::sidecar_develop(
            &recipe,
            &m,
            "LOCAL.ARW",
            None,
        ))),
        ..Default::default()
    };
    let read = |xml: &str| {
        crate::xmp::parse_photo_settings(Path::new("local.xmp"), xml)
            .unwrap()
            .apply(
                &base,
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .unwrap()
            .masks
    };
    let xml = write_new(&data);
    assert_eq!(xml.matches(r#"rawmakase:EntireImage="true""#).count(), 2);
    assert_eq!(
        xml.matches(r#"LumRange="0.000000 0.000000 1.000000 1.000000""#)
            .count(),
        3,
        "{xml}"
    );
    assert_eq!(
        merge(&xml, &data, SidecarFields::ALL_WITH_DEVELOP).unwrap(),
        MergeOutcome::Unchanged
    );
    // Merged into a sidecar that never declared the `rawmakase` prefix.
    let other = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="0.00"/></rdf:RDF></x:xmpmeta>"#;
    let MergeOutcome::Written(merged) =
        merge(other, &data, SidecarFields::ALL_WITH_DEVELOP).unwrap()
    else {
        panic!("the masks are new to it");
    };
    // Into one that has the prefix for Camera Raw's own namespace, and the
    // next one for RDF's.
    let taken = other
        .replace("rdf:", "rawmakase1:")
        .replace("xmlns:rdf=", "xmlns:rawmakase1=")
        .replace("xmlns:crs=", "xmlns:rawmakase=")
        .replace("crs:Exposure2012", "rawmakase:Exposure2012");
    let MergeOutcome::Written(aliased) =
        merge(&taken, &data, SidecarFields::ALL_WITH_DEVELOP).unwrap()
    else {
        panic!("the masks are new to it");
    };
    for xml in [&xml, &merged, &aliased] {
        let back = read(xml);
        assert_eq!(back.len(), 3);
        assert_eq!(back[0].components[0], recipe.masks[0].components[0]);
        assert_eq!(back[0].components[1].op, MaskOp::Subtract);
        assert_eq!((back[0].amount, back[0].adjust.contrast), (0.5, 0.25));
        // The mask's inversion comes back on its one part, as any other's does.
        assert_eq!(back[1].components[0].shape, MaskShape::EntireImage);
        assert!(back[1].components[0].invert);
        assert_eq!(back[2].components[0].shape, full_range);
    }
    let unmarked = xml.replace(r#"rawmakase:EntireImage="true""#, "");
    assert_eq!(read(&unmarked)[0].components[0].shape, full_range);
    let narrowed = xml.replace(
        "0.000000 0.000000 1.000000 1.000000",
        "0.200000 0.300000 1.000000 1.000000",
    );
    assert!(matches!(
        read(&narrowed)[0].components[0].shape,
        MaskShape::LuminanceRange { low, .. } if (low - 0.3).abs() < 1e-6
    ));
}

#[test]
fn masks_skip_inexact_groups_handle_demorgan_add_intersect_and_strip_control_chars() {
    use crate::camera_data::Metadata;
    use crate::model::masks::{
        BitmapMask, BrushStroke, LocalAdjust, MaskComponent, MaskGroup, MaskOp, MaskShape,
    };
    use crate::model::recipe::Recipe;
    use std::path::Path;

    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let base = Recipe::with_profiles(&m, &[]);
    let linear = |y: f32| MaskShape::Linear {
        from: [0.5, y],
        to: [0.5, y + 0.3],
    };
    let mut recipe = base.clone();
    recipe.masks = vec![
        // H1: inverted Subtract chain cannot be written losslessly -> skipped whole.
        MaskGroup {
            name: "Inverted Subtract".into(),
            invert: true,
            components: vec![
                MaskComponent::new(linear(0.1)),
                MaskComponent {
                    op: MaskOp::Subtract,
                    ..MaskComponent::new(linear(0.4))
                },
            ],
            ..Default::default()
        },
        // H1: invert_after -> skipped whole.
        MaskGroup {
            name: "Invert After".into(),
            components: vec![MaskComponent {
                invert_after: true,
                ..MaskComponent::new(linear(0.1))
            }],
            ..Default::default()
        },
        // H1: partial opacity -> skipped whole.
        MaskGroup {
            name: "Half Opacity".into(),
            components: vec![MaskComponent {
                opacity: 0.5,
                ..MaskComponent::new(linear(0.1))
            }],
            ..Default::default()
        },
        // H2: mixed AI Bitmap + procedural Subtract -> skipped whole.
        MaskGroup {
            name: "Subject Minus Linear".into(),
            components: vec![
                MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                    id: "0000000000000000".into(),
                    width: 4,
                    height: 4,
                    sampling: 1,
                    source: None,
                })),
                MaskComponent {
                    op: MaskOp::Subtract,
                    ..MaskComponent::new(linear(0.2))
                },
            ],
            ..Default::default()
        },
        // L1: lone leading Subtract (both normal and inverted) cannot round-trip
        // because the XMP reader forces the first component to Add -> skipped whole.
        MaskGroup {
            name: "Lone Subtract".into(),
            components: vec![MaskComponent {
                op: MaskOp::Subtract,
                ..MaskComponent::new(linear(0.2))
            }],
            ..Default::default()
        },
        MaskGroup {
            name: "Lone Inverted Subtract".into(),
            invert: true,
            components: vec![MaskComponent {
                op: MaskOp::Subtract,
                ..MaskComponent::new(linear(0.2))
            }],
            ..Default::default()
        },
        // Brush with auto_mask=true depends on image colors -> skipped whole.
        MaskGroup {
            name: "Auto Mask Brush".into(),
            components: vec![MaskComponent::new(MaskShape::Brush {
                strokes: vec![BrushStroke {
                    points: vec![[0.5, 0.5]].into(),
                    radius: 0.05,
                    feather: 0.5,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: true,
                }],
            })],
            ..Default::default()
        },
        // Adjacent same-op/invert Brush components would coalesce on read-back -> skipped whole.
        MaskGroup {
            name: "Adjacent Brushes".into(),
            components: vec![
                MaskComponent::new(MaskShape::Brush {
                    strokes: vec![BrushStroke {
                        points: vec![[0.4, 0.4]].into(),
                        radius: 0.05,
                        feather: 0.5,
                        flow: 0.5,
                        density: 1.0,
                        erase: false,
                        auto_mask: false,
                    }],
                }),
                MaskComponent::new(MaskShape::Brush {
                    strokes: vec![BrushStroke {
                        points: vec![[0.4, 0.4]].into(),
                        radius: 0.05,
                        feather: 0.5,
                        flow: 0.5,
                        density: 1.0,
                        erase: false,
                        auto_mask: false,
                    }],
                }),
            ],
            ..Default::default()
        },
        // LuminanceRange falloff extending past 0 would be shortened by clamping -> skipped whole.
        MaskGroup {
            name: "Clipped Lum Falloff".into(),
            components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                low: 0.125,
                high: 0.75,
                falloff: [0.25, 0.25],
            })],
            ..Default::default()
        },
        // Exact De Morgan Add + Intersect chain + XML control char in name -> kept & cleaned!
        MaskGroup {
            name: "Sky\x07Band".into(),
            invert: true,
            adjust: LocalAdjust {
                exposure: -0.5,
                ..Default::default()
            },
            components: vec![
                MaskComponent::new(linear(0.1)),
                MaskComponent {
                    op: MaskOp::Intersect,
                    invert: false,
                    ..MaskComponent::new(MaskShape::LuminanceRange {
                        low: 0.2,
                        high: 0.8,
                        falloff: [0.05, 0.05],
                    })
                },
            ],
            ..Default::default()
        },
    ];

    let dev = crate::xmp::write::sidecar_develop(&recipe, &m, "MASKS.ARW", None);
    let data = SidecarMetadata {
        now: "2026-12-25T12:00:00Z".into(),
        develop: Some(DevelopAction::Settings(dev)),
        ..Default::default()
    };
    let xml = write_new(&data);

    // Must be well-formed XML with control char stripped and idempotent on re-merge.
    assert!(!xml.contains('\x07'));
    assert_eq!(
        merge(&xml, &data, SidecarFields::ALL_WITH_DEVELOP).unwrap(),
        MergeOutcome::Unchanged
    );

    let preset = crate::xmp::parse_photo_settings(Path::new("masks.xmp"), &xml).unwrap();
    let back = preset
        .apply(
            &base,
            &m,
            &[],
            None,
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .unwrap();
    // Only the single exact De Morgan group survives; all 6 inexact groups were skipped whole.
    assert_eq!(back.masks.len(), 1);
    assert_eq!(back.masks[0].name, "SkyBand");
    assert_eq!(back.masks[0].components.len(), 2);
    assert!(back.masks[0].components[0].invert);
    assert_eq!(back.masks[0].components[0].op, MaskOp::Add);
    assert!(back.masks[0].components[1].invert);
    // De Morgan swapped Intersect -> Add!
    assert_eq!(back.masks[0].components[1].op, MaskOp::Add);
}

#[test]
fn matches_develop_and_is_external_develop_distinguish_echo_vs_external() {
    use crate::camera_data::Metadata;
    use crate::model::recipe::Recipe;

    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        daylight_wb: [2., 1., 1.5],
        ..Default::default()
    };
    let mut recipe = Recipe::with_profiles(&m, &[]);
    recipe.exposure = 1.25;
    recipe.rotation = 1;

    let dev = crate::xmp::write::sidecar_develop(&recipe, &m, "ECHO.ARW", None);
    let data = SidecarMetadata {
        now: "2026-12-25T12:00:00Z".into(),
        rating: 2,
        develop: Some(DevelopAction::Settings(dev.clone())),
        ..Default::default()
    };
    let rawmakase_xml = write_new(&data);

    // Identical echo matches even after an external tool updates rating or uses
    // another namespace prefix.
    let rating_edited = rawmakase_xml.replace("xmp:Rating=\"2\"", "xmp:Rating=\"5\"");
    assert!(matches_develop(&rating_edited, &dev));
    // Changing either Exposure or Orientation breaks the echo match.
    let exposure_edited =
        rawmakase_xml.replace("crs:Exposure2012=\"+1.25\"", "crs:Exposure2012=\"+2.00\"");
    assert!(!matches_develop(&exposure_edited, &dev));
    let orientation_edited =
        rawmakase_xml.replace("tiff:Orientation=\"6\"", "tiff:Orientation=\"1\"");
    assert!(!matches_develop(&orientation_edited, &dev));

    // A Lightroom sidecar (with crs:Version) is recognized as external.
    let lr_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="17.2"
    crs:AlreadyApplied="False"
    crs:HasSettings="True"
    crs:Exposure2012="+0.50"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    assert!(is_external_develop(lr_xmp, Some(lr_xmp)));
    assert!(is_external_develop(lr_xmp, None));

    // A synthetic sidecar without crs:Version is still recognized as external
    // when its crs:* properties and tiff:Orientation match lr_text verbatim,
    // but a rotated sidecar no longer matches so REVERT_DEVELOP can restore it.
    let synthetic_lr = lr_xmp.replace(
        "crs:Version=\"17.2\"",
        "xmlns:tiff=\"http://ns.adobe.com/tiff/1.0/\" tiff:Orientation=\"1\"",
    );
    assert!(is_external_develop(&synthetic_lr, Some(&synthetic_lr)));
    let rotated_synthetic =
        synthetic_lr.replace("tiff:Orientation=\"1\"", "tiff:Orientation=\"6\"");
    assert!(!is_external_develop(
        &rotated_synthetic,
        Some(&synthetic_lr)
    ));

    // RAWmakase's own rewritten sidecar (no crs:Version, different settings) is
    // NOT external, so REVERT_DEVELOP can safely replace it.
    assert!(!is_external_develop(&rawmakase_xml, Some(lr_xmp)));
    assert!(!is_external_develop(&rawmakase_xml, Some(&synthetic_lr)));
    assert!(!is_external_develop(&rawmakase_xml, None));

    // A cleared sidecar (crs:HasSettings="False") is not external develop.
    let cleared = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:HasSettings="False"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    assert!(!is_external_develop(cleared, Some(lr_xmp)));
}

#[test]
fn fresh_sidecar_writes_xmp_dm_pick_and_digikam_pick_label_for_all_states() {
    for (flag, want_dm, want_dk) in [(1, Some("1"), "3"), (0, None, "0"), (-1, Some("-1"), "1")] {
        let data = SidecarMetadata {
            creator_tool: "RAWmakase 0.15.0".into(),
            now: "2026-12-30T12:00:00Z".into(),
            flag,
            ..Default::default()
        };
        let xml = write_new(&data);
        match want_dm {
            Some(v) => {
                assert!(
                    xml.contains("xmlns:xmpDM=\"http://ns.adobe.com/xmp/1.0/DynamicMedia/\""),
                    "flag={flag}: {xml}"
                );
                assert!(
                    xml.contains(&format!("xmpDM:pick=\"{v}\"")),
                    "flag={flag}: {xml}"
                );
            }
            None => {
                assert!(!xml.contains("xmpDM:pick"), "flag={flag}: {xml}");
            }
        }
        assert!(
            xml.contains(&format!("digiKam:PickLabel=\"{want_dk}\"")),
            "flag={flag}: {xml}"
        );
        assert_eq!(descriptive::read(&xml).unwrap().flag, Some(flag));
        assert_eq!(
            merge(&xml, &data, SidecarFields::ALL).unwrap(),
            MergeOutcome::Unchanged,
            "flag={flag} re-merge ALL"
        );
        assert_eq!(
            merge(&xml, &data, SidecarFields::FLAG).unwrap(),
            MergeOutcome::Unchanged,
            "flag={flag} re-merge FLAG"
        );
    }

    // Fresh unflagged sidecar omits xmpDM:pick so a subsequent digiKam pick
    // edit still reads back as picked, while unflagging a previously picked
    // sidecar explicitly writes xmpDM:pick="0" for Lightroom Classic.
    let unflagged = SidecarMetadata {
        creator_tool: "RAWmakase 0.15.0".into(),
        now: "2026-12-30T12:00:00Z".into(),
        rating: 4,
        flag: 0,
        ..Default::default()
    };
    let fresh_unflagged = write_new(&unflagged);
    let after_digikam =
        fresh_unflagged.replace("digiKam:PickLabel=\"0\"", "digiKam:PickLabel=\"3\"");
    assert_eq!(descriptive::read(&after_digikam).unwrap().flag, Some(1));

    let picked = SidecarMetadata {
        flag: 1,
        ..unflagged.clone()
    };
    let MergeOutcome::Written(after_pick) =
        merge(&fresh_unflagged, &picked, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected pick write");
    };
    assert!(after_pick.contains("xmpDM:pick=\"1\""), "{after_pick}");
    assert!(
        after_pick.contains("digiKam:PickLabel=\"3\""),
        "{after_pick}"
    );
    let MergeOutcome::Written(after_unflag) =
        merge(&after_pick, &unflagged, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected unflag write");
    };
    assert!(after_unflag.contains("xmpDM:pick=\"0\""), "{after_unflag}");
    assert!(
        after_unflag.contains("digiKam:PickLabel=\"0\""),
        "{after_unflag}"
    );
    assert_eq!(descriptive::read(&after_unflag).unwrap().flag, Some(0));
}

#[test]
fn xmp_dm_pick_merge_updates_both_representations_and_resolves_conflicts() {
    let now = "2026-12-30T12:00:00Z".to_string();

    // 1. Existing digiKam-only picked sidecar gains xmpDM:pick="1" on FLAG merge.
    let digikam_picked = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    digiKam:PickLabel="3"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let picked = SidecarMetadata {
        now: now.clone(),
        flag: 1,
        ..Default::default()
    };
    let MergeOutcome::Written(xml) = merge(digikam_picked, &picked, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected xmpDM:pick to be added");
    };
    assert!(xml.contains("xmpDM:pick=\"1\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"3\""), "{xml}");
    assert_eq!(
        merge(&xml, &picked, SidecarFields::FLAG).unwrap(),
        MergeOutcome::Unchanged
    );

    // 1b. Unflagging a digiKam-only picked sidecar updates digiKam:PickLabel="0"
    // without introducing xmpDM:pick="0".
    let unflagged = SidecarMetadata {
        now: now.clone(),
        flag: 0,
        ..Default::default()
    };
    let MergeOutcome::Written(xml) =
        merge(digikam_picked, &unflagged, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected digiKam:PickLabel to clear");
    };
    assert!(!xml.contains("xmpDM:pick"), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"0\""), "{xml}");

    // 2. Existing Lightroom-only picked sidecar gains digiKam:PickLabel="3".
    let lr_picked = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmpDM:pick="1"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(xml) = merge(lr_picked, &picked, SidecarFields::FLAG).unwrap() else {
        panic!("expected digiKam:PickLabel to be added");
    };
    assert!(xml.contains("xmpDM:pick=\"1\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"3\""), "{xml}");

    // 3. Conflicting xmpDM:pick="0" + stale digiKam:PickLabel="3" rewrites both
    // to unflagged when catalog flag is 0.
    let stale_digikam = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmpDM:pick="0"
    digiKam:PickLabel="3"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(xml) = merge(stale_digikam, &unflagged, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected stale digiKam:PickLabel to be cleared");
    };
    assert!(xml.contains("xmpDM:pick=\"0\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"0\""), "{xml}");
    assert_eq!(descriptive::read(&xml).unwrap().flag, Some(0));

    // 4. Malformed xmpDM:pick or malformed digiKam:PickLabel is repaired on flag=0.
    let malformed_dm = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmpDM:pick="garbage"
    digiKam:PickLabel="0"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(xml) = merge(malformed_dm, &unflagged, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected malformed xmpDM:pick to be repaired");
    };
    assert!(xml.contains("xmpDM:pick=\"0\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"0\""), "{xml}");

    // 4b. Repairing malformed xmpDM:pick on flag=0 preserves digiKam Pending ("2").
    let malformed_dm_pending = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmpDM:pick="garbage"
    digiKam:PickLabel="2"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(xml) =
        merge(malformed_dm_pending, &unflagged, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected malformed xmpDM:pick to be repaired while preserving Pending");
    };
    assert!(xml.contains("xmpDM:pick=\"0\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"2\""), "{xml}");
    assert_eq!(
        merge(&xml, &unflagged, SidecarFields::FLAG).unwrap(),
        MergeOutcome::Unchanged
    );

    // 4c. Rating-only merge on a negative-rating sidecar that already carries
    // an explicit xmpDM:pick preserves that xmpDM:pick untouched.
    let neg_rating_with_pick = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmp:Rating="-1"
    xmpDM:pick="1"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let rating_only = SidecarMetadata {
        now: now.clone(),
        rating: 4,
        flag: 0,
        ..Default::default()
    };
    let MergeOutcome::Written(xml) =
        merge(neg_rating_with_pick, &rating_only, SidecarFields::RATING).unwrap()
    else {
        panic!("expected rating update");
    };
    assert!(xml.contains("xmp:Rating=\"4\""), "{xml}");
    assert!(xml.contains("xmpDM:pick=\"1\""), "{xml}");
    assert_eq!(descriptive::read(&xml).unwrap().flag, Some(1));

    // 4d. FLAG merge with flag=0 on a negative-rating sidecar that already has
    // digiKam:PickLabel="0" or "2" (and no xmpDM:pick) rewrites xmp:Rating="0"
    // without introducing xmpDM:pick="0" and preserves Pending ("2").
    for pick_label in ["0", "2"] {
        let neg_with_dk_unflagged = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmp:Rating="-1"
    digiKam:PickLabel="{pick_label}"/>
 </rdf:RDF>
</x:xmpmeta>"#
        );
        let MergeOutcome::Written(xml) =
            merge(&neg_with_dk_unflagged, &unflagged, SidecarFields::FLAG).unwrap()
        else {
            panic!("expected negative rating rewrite for PickLabel={pick_label}");
        };
        assert!(xml.contains("xmp:Rating=\"0\""), "{xml}");
        assert!(
            xml.contains(&format!("digiKam:PickLabel=\"{pick_label}\"")),
            "{xml}"
        );
        assert!(!xml.contains("xmpDM:pick"), "{xml}");
        assert_eq!(descriptive::read(&xml).unwrap().flag, Some(0));
        assert_eq!(
            merge(&xml, &unflagged, SidecarFields::FLAG).unwrap(),
            MergeOutcome::Unchanged
        );
    }

    let malformed_dk = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmpDM:pick="0"
    digiKam:PickLabel="99"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(xml) = merge(malformed_dk, &unflagged, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected malformed digiKam:PickLabel to be repaired");
    };
    assert!(xml.contains("xmpDM:pick=\"0\""), "{xml}");
    assert!(xml.contains("digiKam:PickLabel=\"0\""), "{xml}");

    // 5. Lightroom-only unflagged (xmpDM:pick="0") and xmpDM:pick="0" + digiKam
    // Pending (PickLabel="2") are Unchanged on flag=0.
    let lr_unflagged = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmpDM:pick="0"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    assert_eq!(
        merge(lr_unflagged, &unflagged, SidecarFields::FLAG).unwrap(),
        MergeOutcome::Unchanged
    );

    let lr_unflagged_pending = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    xmlns:digiKam="http://www.digikam.org/ns/1.0/"
    xmpDM:pick="0"
    digiKam:PickLabel="2"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    assert_eq!(
        merge(lr_unflagged_pending, &unflagged, SidecarFields::FLAG).unwrap(),
        MergeOutcome::Unchanged
    );

    // 6. Element-form <xmpDM:pick> is replaced cleanly while sibling xmpDM:*
    // properties, custom namespace prefixes, and colliding xmpDM prefixes survive.
    let elem_and_siblings = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:dm="http://ns.adobe.com/xmp/1.0/DynamicMedia/"
    dm:shotName="A001_C002">
   <dm:pick>-1</dm:pick>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(xml) =
        merge(elem_and_siblings, &picked, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected element-form dm:pick to update");
    };
    assert!(xml.contains("dm:shotName=\"A001_C002\""), "{xml}");
    assert!(xml.contains("dm:pick=\"1\""), "{xml}");
    assert!(!xml.contains("<dm:pick>"), "{xml}");
    assert!(!xml.contains("xmlns:xmpDM="), "{xml}");
    assert_eq!(descriptive::read(&xml).unwrap().flag, Some(1));

    let colliding_prefix = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmpDM="http://example.com/custom-xmpDM/"
    xmpDM:custom="keep"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    let MergeOutcome::Written(xml) = merge(colliding_prefix, &picked, SidecarFields::FLAG).unwrap()
    else {
        panic!("expected pick write with prefix collision");
    };
    assert!(xml.contains("xmpDM:custom=\"keep\""), "{xml}");
    assert!(
        xml.contains("xmlns:ns1=\"http://ns.adobe.com/xmp/1.0/DynamicMedia/\""),
        "{xml}"
    );
    assert!(xml.contains("ns1:pick=\"1\""), "{xml}");
    assert_eq!(descriptive::read(&xml).unwrap().flag, Some(1));

    // 7. Rating-only merge leaves xmpDM:pick untouched.
    let rated = SidecarMetadata {
        now,
        rating: 4,
        flag: 0,
        ..Default::default()
    };
    let MergeOutcome::Written(xml) = merge(lr_picked, &rated, SidecarFields::RATING).unwrap()
    else {
        panic!("expected rating write");
    };
    assert!(xml.contains("xmp:Rating=\"4\""), "{xml}");
    assert!(xml.contains("xmpDM:pick=\"1\""), "{xml}");
    assert_eq!(descriptive::read(&xml).unwrap().flag, Some(1));
}

/// A mask's own light is written beside the nearest relative Temp and Tint, which is what
/// Lightroom shows, and read back exactly; when another application changed those, they
/// count instead.
#[test]
fn a_mask_light_round_trips_beside_lightrooms_relative_values() {
    use crate::camera_data::Metadata;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape, MaskWhiteBalance};
    use crate::model::recipe::Recipe;
    use std::path::Path;

    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.52],
        ],
        ..Default::default()
    };
    let light = MaskWhiteBalance {
        temperature: 5000.,
        tint: 10.,
    };
    let mut recipe = Recipe {
        temperature: 5500.,
        tint: -15.,
        ..Default::default()
    };
    recipe.masks = vec![MaskGroup {
        name: "Window".into(),
        adjust: LocalAdjust {
            white_balance: Some(light),
            exposure: 0.5,
            ..Default::default()
        },
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.1, 0.5],
            to: [0.9, 0.5],
        })],
        ..Default::default()
    }];
    let write = |recipe: &Recipe, m: &Metadata| {
        let data = SidecarMetadata {
            now: "2027-01-01T12:00:00Z".into(),
            develop: Some(DevelopAction::Settings(crate::xmp::write::sidecar_develop(
                recipe,
                m,
                "LIGHT.ARW",
                None,
            ))),
            ..Default::default()
        };
        let xml = write_new(&data);
        assert_eq!(
            merge(&xml, &data, SidecarFields::ALL_WITH_DEVELOP).unwrap(),
            MergeOutcome::Unchanged
        );
        xml
    };
    let read = |xml: &str| {
        crate::xmp::parse_photo_settings(Path::new("light.xmp"), xml)
            .unwrap()
            .apply(
                &Recipe::default(),
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .unwrap()
            .masks[0]
            .adjust
    };
    let xml = write(&recipe, &m);
    assert!(xml.contains("crs:LocalTemperature=\"-0.363636\""), "{xml}");
    assert!(xml.contains("crs:LocalTint=\"0.500000\""), "{xml}");
    assert_eq!(read(&xml), recipe.masks[0].adjust);

    // Lightroom moved Temp and kept the attribute it doesn't know.
    let moved = xml.replace(
        "crs:LocalTemperature=\"-0.363636\"",
        "crs:LocalTemperature=\"0.200000\"",
    );
    let back = read(&moved);
    assert_eq!(back.white_balance, None);
    assert_eq!((back.temperature, back.tint), (0.2, 0.5));
    // A light that can't be read leaves the relative values.
    let bad = xml.replace("LocalWhiteBalance=\"5000", "LocalWhiteBalance=\"5");
    assert_eq!(read(&bad).white_balance, None);

    // Lightroom multiplies by an Amount past 100, which a light stops at.
    recipe.masks[0].amount = 2.;
    assert!(write(&recipe, &m).contains("crs:LocalTint=\"0.250000\""));
    // A mask without a light writes nothing of RAWmakase's.
    recipe.masks[0].adjust.white_balance = None;
    assert!(!write(&recipe, &m).contains("LocalWhiteBalance"));
}

/// Point Color and Grain in a mask use Lightroom's own names and units, and what
/// Lightroom writes for them reads back: its empty selection as no swatches.
#[test]
fn mask_point_color_and_grain_round_trip_in_lightrooms_fields() {
    use crate::camera_data::Metadata;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    use crate::model::point_color::PointColor;
    use crate::model::recipe::Recipe;
    use std::path::Path;

    let m = Metadata {
        width: 3000,
        height: 2000,
        wb: [2., 1., 1.5],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.52],
        ],
        ..Default::default()
    };
    let recipe = Recipe {
        masks: vec![MaskGroup {
            name: "Sky".into(),
            adjust: LocalAdjust {
                grain: -0.25,
                ..Default::default()
            },
            point_colors: vec![
                PointColor {
                    shift: [0.25, -0.5, 0.125],
                    variance: 0.75,
                    ..PointColor::sampled([3.5, 0.5, 0.25])
                },
                PointColor {
                    shift: [0., 0.5, 0.],
                    variance: -0.5,
                    ..PointColor::sampled([1., 0.75, 0.5])
                },
            ],
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.1, 0.5],
                to: [0.9, 0.5],
            })],
            ..Default::default()
        }],
        ..Default::default()
    };
    let write = |recipe: &Recipe| {
        write_new(&SidecarMetadata {
            now: "2027-01-01T12:00:00Z".into(),
            develop: Some(DevelopAction::Settings(crate::xmp::write::sidecar_develop(
                recipe, &m, "SKY.ARW", None,
            ))),
            ..Default::default()
        })
    };
    let read = |xml: &str| {
        crate::xmp::parse_photo_settings(Path::new("sky.xmp"), xml)
            .unwrap()
            .apply(
                &Recipe::default(),
                &m,
                &[],
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .unwrap()
    };
    let mut recipe = recipe;
    // Size and Roughness are the photo's, and shape a mask's Grain with no Amount set.
    recipe.effects.grain_size = 0.75;
    recipe.effects.grain_roughness = 0.25;
    recipe.effects.grain_seed = 7;
    let xml = write(&recipe);
    assert!(xml.contains("crs:LocalGrain=\"-0.250000\""), "{xml}");
    assert!(xml.contains("<crs:LocalPointColors>"), "{xml}");
    assert!(xml.contains("<rdf:li>0.750000</rdf:li>"), "{xml}");
    let back = read(&xml);
    assert_eq!(back.masks.len(), 1);
    assert_eq!(back.masks[0].adjust, recipe.masks[0].adjust);
    let shape = |r: &Recipe| [r.effects.grain_size, r.effects.grain_roughness];
    assert_eq!(shape(&back), shape(&recipe));
    assert_eq!(back.effects.grain_seed, 7);
    assert!(back.point_colors.is_empty(), "the photo's own stay apart");
    let close = |a: &PointColor, b: &PointColor| {
        let all = |p: &PointColor| {
            [
                &p.source[..],
                &p.shift,
                &p.hue_range,
                &p.saturation_range,
                &p.luminance_range,
                &[p.range, p.variance],
            ]
            .concat()
        };
        all(a).iter().zip(all(b)).all(|(a, b)| (a - b).abs() < 1e-5)
    };
    let (a, b) = (&back.masks[0].point_colors, &recipe.masks[0].point_colors);
    assert!(
        a.len() == 2 && a.iter().zip(b).all(|(a, b)| close(a, b)),
        "{a:?}"
    );

    // Neither is written for a mask without it.
    let mut plain = recipe.clone();
    plain.masks[0].adjust.grain = 0.;
    plain.masks[0].adjust.exposure = 0.5;
    plain.masks[0].point_colors.clear();
    let xml = write(&plain);
    assert!(
        !xml.contains("LocalGrain") && !xml.contains("LocalPointColors"),
        "{xml}"
    );
    // Lightroom's empty selection.
    let empty = format!(
        "<crs:LocalPointColors><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></crs:LocalPointColors>\
         <crs:LocalColorVariance><rdf:Seq><rdf:li>-50.000000</rdf:li></rdf:Seq></crs:LocalColorVariance>\
         <crs:CorrectionMasks>",
        ["-1.000000"; 19].join(", ")
    );
    let back = read(&xml.replacen("<crs:CorrectionMasks>", &empty, 1));
    assert_eq!(back.masks.len(), 1);
    assert!(back.masks[0].point_colors.is_empty());

    // A Lightroom catalog names the values.
    let lua = r#"{ { CorrectionName = "Sky", CorrectionAmount = 1, LocalGrain = 0.5,
        LocalPointColors = { { SrcHue = 3.5, SrcSat = 0.5, SrcLum = 0.25,
            HueShift = 0.25, SatScale = 0, LumScale = 0, RangeAmount = 0.5,
            HueRange = { LowerNone = 0, LowerFull = 0.3, UpperFull = 0.7, UpperNone = 1 },
            SatRange = { LowerNone = 0, LowerFull = 0.3, UpperFull = 0.7, UpperNone = 1 },
            LumRange = { LowerNone = 0, LowerFull = 0.3, UpperFull = 0.7, UpperNone = 1 } } },
        LocalColorVariance = { 0.4 },
        CorrectionMasks = { { What = "Mask/Gradient", MaskBlendMode = 0,
            FullX = 0.5, FullY = 0, ZeroX = 0.5, ZeroY = 1 } } } }"#;
    let local = [(
        "MaskGroupBasedCorrections".to_string(),
        crate::xmp::local::Node::from_lua(lua).unwrap(),
    )]
    .into();
    let converted = crate::xmp::local::convert(
        &local,
        crate::model::image_frame::ImageFrame::for_metadata(&m),
    );
    assert!(converted.skipped.is_empty(), "{:?}", converted.skipped);
    let mask = &converted.masks.unwrap()[0];
    assert_eq!(mask.adjust.grain, 0.5);
    assert_eq!(mask.point_colors[0].shift, [0.25, 0., 0.]);
    assert_eq!(mask.point_colors[0].variance, 0.4);
}
