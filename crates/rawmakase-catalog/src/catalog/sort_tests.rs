//! The Library's sort orders (see `sort`).

/// Lightroom Classic 15.6's sortType for each order RAWmakase has
/// (measured, #998), both ways.
#[test]
fn orders_read_and_write_lightroom_sort_types() {
    use super::Sort;
    for (sort, stored) in [
        (Sort::CaptureTime, "captureTime"),
        (Sort::AddedOrder, "addedOrder"),
        (Sort::EditTime, "touchTime"),
        (Sort::Rating, "rating"),
        (Sort::Pick, "pick"),
        (Sort::LabelColor, "labelColor"),
        (Sort::LabelText, "colorLabels"),
        (Sort::FileName, "fileName"),
        (Sort::Extension, "extension"),
        (Sort::AspectRatio, "aspectRatioCache"),
        (Sort::Custom, "positionInCollection"),
    ] {
        assert_eq!(sort.lightroom(), stored);
        assert_eq!(Sort::from_lightroom(stored), Some(sort));
    }
    // Lightroom's orders RAWmakase hasn't.
    assert_eq!(Sort::from_lightroom("touchCount"), None);
    assert_eq!(super::lightroom_direction(true), "descending");
}

use super::*;
use crate::catalog::{FolderId, StackPlace};

#[test]
fn file_names_sort_as_people_read_them() {
    assert_eq!(natural("Ärger.jpg", "ärger.jpg"), Ordering::Equal);
    assert_eq!(natural("Øst.jpg", "zebra.jpg"), Ordering::Greater);
    let mut names = [
        "img_10.jpg",
        "IMG_9.jpg",
        "img_010b.jpg",
        "a.jpg",
        "IMG_9.jpg",
    ];
    names.sort_by(|a, b| natural(a, b));
    assert_eq!(
        names,
        [
            "a.jpg",
            "IMG_9.jpg",
            "IMG_9.jpg",
            "img_10.jpg",
            "img_010b.jpg"
        ]
    );
}

#[test]
fn labels_sort_in_lightrooms_colour_order() {
    let mut labels = ["", "Purple", "Client", "Red", "Green"];
    labels.sort_by_key(|l| label_rank(l));
    assert_eq!(labels, ["Red", "Green", "Purple", "Client", ""]);
}

/// A photo with id `id`, file name `filename` and capture time `captured`,
/// otherwise unrated, unflagged and unlabelled.
fn photo(id: i64, filename: &str, captured: &str) -> Photo {
    Photo {
        id: PhotoId(id),
        filename: filename.into(),
        captured: captured.into(),
        ..Photo::default()
    }
}

/// The ids of `photos` sorted by `sort` either way, as the Library shows
/// them: `photos` put in capture order first, as the catalog lists them.
fn order(photos: &mut [Photo], sort: Sort, keys: &Keys, reverse: bool) -> Vec<i64> {
    photos.sort_by(capture_order);
    let mut indices: Vec<usize> = (0..photos.len()).collect();
    sort.sort(photos, &mut indices, keys, reverse);
    indices.into_iter().map(|i| photos[i].id.0).collect()
}

#[test]
fn capture_order_is_by_time_then_file_name_then_id_with_no_time_first() {
    let mut photos = [
        photo(4, "b.ARW", "2024-01-01 10:00:00"),
        photo(3, "a.ARW", "2024-01-01 10:00:00"),
        photo(5, "a.ARW", "2024-01-01 10:00:00"),
        photo(2, "z.ARW", "2023-12-31 23:59:59"),
        photo(6, "c.ARW", ""),
    ];
    // By bytes, as the catalog's query orders them: "B" before "a".
    photos[0].filename = "B.ARW".into();
    assert_eq!(
        order(&mut photos, Sort::CaptureTime, &Keys::None, false),
        [6, 2, 4, 3, 5]
    );
    // Reversed, the whole of it: photos taken together too.
    assert_eq!(
        order(&mut photos, Sort::CaptureTime, &Keys::None, true),
        [5, 3, 4, 2, 6]
    );
}

#[test]
fn photos_alike_stay_in_capture_order_either_way() {
    let mut photos = [
        photo(1, "a.ARW", "2024-01-03"),
        photo(2, "b.ARW", "2024-01-01"),
        photo(3, "c.ARW", "2024-01-02"),
        photo(4, "d.ARW", "2024-01-04"),
    ];
    photos[0].rating = 3;
    photos[3].rating = 3;
    // 2 and 3 are unrated, 1 and 4 have three stars.
    assert_eq!(
        order(&mut photos, Sort::Rating, &Keys::None, false),
        [2, 3, 1, 4]
    );
    assert_eq!(
        order(&mut photos, Sort::Rating, &Keys::None, true),
        [1, 4, 2, 3]
    );
    // Every photo alike: capture order, whichever way.
    for reverse in [false, true] {
        assert_eq!(
            order(&mut photos, Sort::LabelText, &Keys::None, reverse),
            [2, 3, 1, 4]
        );
    }
}

#[test]
fn each_order_sorts_by_its_own_key() {
    let mut photos = [
        photo(1, "IMG_10.jpg", "2024-01-01"),
        photo(2, "img_9.CR3", "2024-01-02"),
        photo(3, "Card", "2024-01-03"),
    ];
    photos[0].flag = 1;
    photos[1].flag = -1;
    photos[0].label = "Purple".into();
    photos[1].label = "yellow".into();
    photos[2].label = "Red".into();
    let none = &Keys::None;
    assert_eq!(order(&mut photos, Sort::AddedOrder, none, true), [3, 2, 1]);
    assert_eq!(order(&mut photos, Sort::Pick, none, false), [2, 3, 1]);
    // Colors in Lightroom's order; "yellow" isn't its Yellow, so it is
    // another label, after the colors.
    assert_eq!(order(&mut photos, Sort::LabelColor, none, false), [3, 1, 2]);
    // By the label's text, case aside.
    assert_eq!(order(&mut photos, Sort::LabelText, none, false), [1, 3, 2]);
    assert_eq!(order(&mut photos, Sort::FileName, none, false), [3, 2, 1]);
    // No extension first, then case aside.
    assert_eq!(order(&mut photos, Sort::Extension, none, false), [3, 2, 1]);
}

#[test]
fn missing_keys_sort_where_the_library_shows_them() {
    let mut photos = [
        photo(1, "a.ARW", "2024-01-01"),
        photo(2, "b.ARW", "2024-01-02"),
        photo(3, "c.ARW", "2024-01-03"),
        photo(4, "d.ARW", "2024-01-04"),
    ];
    photos[2].label = "Client".into();
    // No label after every other, either way round.
    let labels = order(&mut photos, Sort::LabelColor, &Keys::None, false);
    assert_eq!(labels, [3, 1, 2, 4]);
    let labels = order(&mut photos, Sort::LabelColor, &Keys::None, true);
    assert_eq!(labels, [1, 2, 4, 3]);

    // Photos never edited come first, as the oldest; reversed, last.
    let edited = Keys::EditTimes(HashMap::from([
        (PhotoId(1), "2024-02-02 00:00:00".into()),
        (PhotoId(3), "2024-02-01 00:00:00".into()),
    ]));
    assert_eq!(
        order(&mut photos, Sort::EditTime, &edited, false),
        [2, 4, 3, 1]
    );
    assert_eq!(
        order(&mut photos, Sort::EditTime, &edited, true),
        [1, 3, 2, 4]
    );

    // Photos of unknown shape go last either way.
    let aspects = Keys::Aspects(HashMap::from([(PhotoId(2), 1.5), (PhotoId(4), 0.75)]));
    assert_eq!(
        order(&mut photos, Sort::AspectRatio, &aspects, false),
        [4, 2, 1, 3]
    );
    assert_eq!(
        order(&mut photos, Sort::AspectRatio, &aspects, true),
        [2, 4, 1, 3]
    );

    // A photo not in the custom order goes last; reversed, first.
    let positions = Keys::Positions(HashMap::from([(PhotoId(3), 0), (PhotoId(1), 1)]));
    assert_eq!(
        order(&mut photos, Sort::Custom, &positions, false),
        [3, 1, 2, 4]
    );
    assert_eq!(
        order(&mut photos, Sort::Custom, &positions, true),
        [2, 4, 1, 3]
    );

    // Without its keys, an order leaves every photo alike.
    for sort in [Sort::EditTime, Sort::AspectRatio, Sort::Custom] {
        assert_eq!(order(&mut photos, sort, &Keys::None, true), [1, 2, 3, 4]);
    }
}

#[test]
fn keys_and_capture_order_are_the_catalogs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    let names = ["b.ARW", "a.ARW", "c.ARW", "d.ARW"];
    for name in names {
        std::fs::write(folder.join(name), format!("synthetic {name}"))?;
    }
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let id = |cat: &Catalog, name: &str| -> Result<PhotoId> {
        Ok(cat
            .photos()?
            .into_iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id)
    };
    let [b, a, c, d] = names.map(|n| id(&cat, n).unwrap());
    // b and a taken together, c earlier, d's time unknown.
    cat.fill_capture_times(&[
        (b, "2024-05-01 12:00:00".into()),
        (a, "2024-05-01 12:00:00".into()),
        (c, "2024-04-01 08:00:00".into()),
    ])?;
    let photos = cat.photos()?;
    let listed: Vec<_> = photos.iter().map(|p| p.id).collect();
    assert_eq!(listed, [d, c, a, b]);
    let mut sorted = photos.clone();
    sorted.reverse();
    sorted.sort_by(capture_order);
    assert_eq!(sorted.iter().map(|p| p.id).collect::<Vec<_>>(), listed);

    // Custom Order reads the collection's own order.
    let (collection, _) = cat.create_collection_of("Picks", None, &[a, b, c])?;
    cat.arrange_collection(collection, &[c, a, b])?;
    let custom = Sort::Custom.keys(&cat, Some(collection))?;
    let mut indices: Vec<usize> = (0..photos.len()).collect();
    Sort::Custom.sort(&photos, &mut indices, &custom, false);
    let shown: Vec<_> = indices.iter().map(|&i| photos[i].id).collect();
    // d isn't in the collection: last.
    assert_eq!(shown, [c, a, b, d]);
    assert!(matches!(Sort::Custom.keys(&cat, None)?, Keys::Positions(p) if p.is_empty()));
    assert!(matches!(Sort::Rating.keys(&cat, None)?, Keys::None));
    // Nothing edited yet: no edit times.
    assert!(matches!(Sort::EditTime.keys(&cat, None)?, Keys::EditTimes(t) if t.is_empty()));
    Ok(())
}

/// One folder of A, B and C, captured in that order, where A and B are a
/// stack with A on top and B has five stars: the ids shown by `sort`, either
/// way, with the stack expanded or collapsed, as All Photographs and folders
/// show them.
fn stacked_order(sort: Sort, reverse: bool, collapsed: bool, shown: &[usize]) -> Vec<i64> {
    let place = |index| {
        Some(StackPlace {
            id: crate::ids::StackId(7),
            index,
            count: 2,
            collapsed,
        })
    };
    let mut photos = [
        photo(1, "c.ARW", "2024-01-01"),
        photo(2, "a.ARW", "2024-01-02"),
        photo(3, "b.ARW", "2024-01-03"),
    ];
    for p in &mut photos {
        p.folder = FolderId(1);
    }
    photos[0].stack = place(0);
    photos[1].stack = place(1);
    photos[1].rating = 5;
    let mut indices = shown.to_vec();
    sort.sort(&photos, &mut indices, &Keys::None, reverse);
    stacked(&photos, indices)
        .into_iter()
        .map(|i| photos[i].id.0)
        .collect()
}

#[test]
fn a_stack_shows_together_where_its_top_sorts() {
    let all = [0, 1, 2];
    // Sorted alone, B would come first; its stack shows where A sorts.
    assert_eq!(stacked_order(Sort::Rating, true, false, &all), [1, 2, 3]);
    assert_eq!(stacked_order(Sort::Rating, true, true, &all), [1, 3]);
    assert_eq!(stacked_order(Sort::Rating, false, false, &all), [1, 2, 3]);
    assert_eq!(stacked_order(Sort::Rating, false, true, &all), [1, 3]);
    // By file name: B (a.ARW), C (b.ARW), A (c.ARW), and reversed.
    assert_eq!(stacked_order(Sort::FileName, false, false, &all), [3, 1, 2]);
    assert_eq!(stacked_order(Sort::FileName, false, true, &all), [3, 1]);
    assert_eq!(stacked_order(Sort::FileName, true, false, &all), [1, 2, 3]);
    assert_eq!(stacked_order(Sort::FileName, true, true, &all), [1, 3]);
    assert_eq!(
        stacked_order(Sort::CaptureTime, true, false, &all),
        [3, 1, 2]
    );
    // A filter hiding the top: the stack sorts, and shows collapsed, as B.
    assert_eq!(stacked_order(Sort::Rating, true, true, &[1, 2]), [2, 3]);
    assert_eq!(stacked_order(Sort::FileName, false, true, &[1, 2]), [2, 3]);
    assert_eq!(stacked_order(Sort::FileName, true, false, &[1, 2]), [3, 2]);
}
