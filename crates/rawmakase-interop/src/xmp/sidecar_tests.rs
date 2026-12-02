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
    assert!(xml.contains("digiKam:PickLabel=\"3\""), "{xml}");
    let read = descriptive::read(&xml).unwrap();
    assert_eq!(read.rating, Some(0));
    assert_eq!(read.flag, Some(1));

    // 4. Rated 1..=5 while still rejected (mask RATING only): rewrites
    // xmp:Rating to "4" AND emits digiKam:PickLabel="1" so rejection stays.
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
    assert!(xml.contains("digiKam:PickLabel=\"1\""), "{xml}");
    assert_eq!(descriptive::read(&xml).unwrap().flag, Some(-1));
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
