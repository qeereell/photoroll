use photobase_core::{
    catalog::{self, ensure_catalog, GalleryQuery},
    screenshots::{self, evaluate_screenshot},
};
use rusqlite::Connection;
use std::path::Path;

#[test]
fn test_windows_screenshot_filename_and_resolution() {
    let path = Path::new("D:/Photos/Снимок экрана 2026-11-10 143000.png");
    let score = evaluate_screenshot(path, Some(1920), Some(1080), None, None, None);
    assert!(score.is_screenshot);
    assert_eq!(score.category, "pc_windows");
    assert!(score.score >= 0.8);
    assert!(score.triggers_matched.contains(&"t1_filename_pattern".to_string()));
    assert!(score.triggers_matched.contains(&"t4_pc_resolution:1920x1080".to_string()));
    assert!(score.triggers_matched.contains(&"t5_png_format".to_string()));
}

#[test]
fn test_android_screenshot_naming_and_resolution() {
    let path = Path::new("/storage/emulated/0/DCIM/Screenshots/Screenshot_20261110-153020_Chrome.jpg");
    let score = evaluate_screenshot(path, Some(1080), Some(2400), None, None, None);
    assert!(score.is_screenshot);
    assert_eq!(score.category, "mobile_android");
    assert!(score.triggers_matched.contains(&"t1_mobile_filename".to_string()));
    assert!(score.triggers_matched.contains(&"t2_directory_path".to_string()));
    assert!(score.triggers_matched.contains(&"t4_android_resolution:1080x2400".to_string()));
}

#[test]
fn test_ios_screenshot_png_and_resolution() {
    let path = Path::new("/var/mobile/Media/DCIM/100APPLE/IMG_9821.PNG");
    let score = evaluate_screenshot(path, Some(1170), Some(2532), None, None, None);
    assert!(score.is_screenshot);
    assert_eq!(score.category, "mobile_ios");
    assert!(score.triggers_matched.contains(&"t1_ios_png_pattern".to_string()));
    assert!(score.triggers_matched.contains(&"t4_ios_resolution:1170x2532".to_string()));
    assert!(score.triggers_matched.contains(&"t5_png_format".to_string()));
}

#[test]
fn test_snipping_tool_software_tag() {
    let path = Path::new("C:/Users/User/Pictures/clip.jpg");
    let score = evaluate_screenshot(path, Some(800), Some(600), None, None, Some("Microsoft Snipping Tool"));
    assert!(score.is_screenshot);
    assert_eq!(score.category, "pc_windows");
    assert!(score.triggers_matched.iter().any(|t| t.starts_with("t3_software")));
}

#[test]
fn test_real_camera_is_never_classified_as_screenshot() {
    let path = Path::new("D:/Vacation/DSC_0042.JPG");
    let score = evaluate_screenshot(
        path,
        Some(6000),
        Some(4000),
        Some("NIKON CORPORATION"),
        Some("NIKON D850"),
        None,
    );
    assert!(!score.is_screenshot);
    assert_eq!(score.category, "unknown");
    assert!(score.score <= 0.1);
    assert!(score.triggers_matched.iter().any(|t| t.starts_with("penalty_camera_make")));
}

#[test]
fn test_database_schema_and_manual_overrides() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("photobase_test_screenshots_{unique}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("catalog.sqlite");
    ensure_catalog(&db_path).unwrap();

    let conn = Connection::open(&db_path).unwrap();
    // Insert dummy root, scan, and photo
    conn.execute("INSERT INTO roots(path) VALUES ('D:/Test')", []).unwrap();
    conn.execute("INSERT INTO scans(root_id, started_ms, status) VALUES (1, 1000, 'done')", []).unwrap();
    conn.execute(
        "INSERT INTO photos(id, path, size_bytes, modified_ns, content_revision) VALUES (1, 'D:/Test/Screenshot 1.png', 1000, '123', 1)",
        [],
    ).unwrap();
    conn.execute(
        "INSERT INTO root_files(root_id, photo_id, seen_scan_id, available) VALUES (1, 1, 1, 1)",
        [],
    ).unwrap();
    conn.execute(
        "INSERT INTO photo_details(photo_id, content_revision, width, height, taken_at, make, model, latitude, longitude, orientation) VALUES (1, 1, 1920, 1080, '2026-11-10T12:00:00', NULL, NULL, NULL, NULL, 1)",
        [],
    ).unwrap();

    // Verify screenshot count after sync
    let count = screenshots::screenshot_count(&db_path).unwrap();
    assert_eq!(count, 1);

    let page = screenshots::list_screenshots(&db_path, None, 0, 10).unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].state, "auto");
    assert_eq!(page.items[0].category, "pc_windows");

    // Test manual action: mark not screenshot ("Это не скриншот")
    screenshots::set_screenshot_action(&db_path, 1, "mark_not_screenshot").unwrap();
    let count_after_reject = screenshots::screenshot_count(&db_path).unwrap();
    assert_eq!(count_after_reject, 0);

    let status = screenshots::get_screenshot_status(&db_path, 1).unwrap().unwrap();
    assert!(!status.is_screenshot);

    // Test gallery query with hide_screenshots
    let q_normal = GalleryQuery {
        hide_screenshots: false,
        ..Default::default()
    };
    let gallery_page = catalog::list_photos(&db_path, &q_normal).unwrap();
    assert_eq!(gallery_page.total, 1);

    // Test manual action: mark as screenshot ("Сделать скриншотом")
    screenshots::set_screenshot_action(&db_path, 1, "mark_as_screenshot").unwrap();
    let count_after_confirm = screenshots::screenshot_count(&db_path).unwrap();
    assert_eq!(count_after_confirm, 1);

    let q_hidden = GalleryQuery {
        hide_screenshots: true,
        ..Default::default()
    };
    let gallery_page_hidden = catalog::list_photos(&db_path, &q_hidden).unwrap();
    assert_eq!(gallery_page_hidden.total, 0, "Screenshot should be hidden when hide_screenshots is true");
}

#[test]
fn screenshot_viewer_neighbors_follow_current_category_and_manual_changes() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("photobase_screenshot_neighbors_{unique}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("catalog.sqlite");
    ensure_catalog(&db).unwrap();
    let conn = Connection::open(&db).unwrap();
    conn.execute("INSERT INTO roots(path) VALUES ('D:/Test')", []).unwrap();
    conn.execute("INSERT INTO scans(root_id, started_ms, status) VALUES (1, 1000, 'done')", []).unwrap();
    for id in 1..=5 {
        let name = if id == 3 { format!("photo_{id}.jpg") } else { format!("Screenshot_{id}.png") };
        conn.execute("INSERT INTO photos(id,path,size_bytes,modified_ns,content_revision) VALUES (?1,?2,1000,'123',1)", rusqlite::params![id, format!("D:/Test/{name}")]).unwrap();
        conn.execute("INSERT INTO root_files(root_id,photo_id,seen_scan_id,available) VALUES (1,?1,1,1)", [id]).unwrap();
        conn.execute("INSERT INTO photo_details(photo_id,content_revision,width,height,taken_at,orientation) VALUES (?1,1,1920,1080,?2,1)", rusqlite::params![id, format!("2026-11-{id:02}T12:00:00")]).unwrap();
    }
    screenshots::screenshot_count(&db).unwrap();
    screenshots::set_screenshot_action(&db, 3, "mark_not_screenshot").unwrap();
    conn.execute("UPDATE screenshots SET category='mobile_android' WHERE photo_id=5", []).unwrap();
    conn.execute("UPDATE screenshots SET category='pc_windows' WHERE photo_id IN (1,2,4)", []).unwrap();
    let q = GalleryQuery { screenshot_category: Some("all".into()), ..Default::default() };
    let page = screenshots::list_screenshots(&db, None, 0, 2).unwrap();
    assert_eq!(page.total, 4);
    assert_eq!(page.items.len(), 2);
    let first = page.items[0].photo.id;
    let next = catalog::photo_neighbors(&db, first, &q).unwrap();
    assert_eq!(next.next.map(|p| p.id), Some(page.items[1].photo.id));
    assert_eq!(next.previous.map(|p| p.id), None);
    let pc = GalleryQuery { screenshot_category: Some("pc_windows".into()), ..Default::default() };
    let pc_neighbors = catalog::photo_neighbors(&db, 4, &pc).unwrap();
    assert_eq!(pc_neighbors.previous.map(|p| p.id), None);
    assert_eq!(pc_neighbors.next.map(|p| p.id), Some(2));
    screenshots::set_screenshot_action(&db, 2, "mark_not_screenshot").unwrap();
    let after = catalog::photo_neighbors(&db, 4, &pc).unwrap();
    assert_eq!(after.next.map(|p| p.id), Some(1));
    assert!(catalog::photo_neighbors(&db, 4, &GalleryQuery { screenshot_category: Some("invalid".into()), ..Default::default() }).is_err());
}
