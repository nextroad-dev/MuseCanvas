//! Slides presentation management & PPTX export commands (E05 & E06).
//! Keeps speaker notes attached to reordered slides, hides script during presentation mode,
//! and preserves untouched slides' content hashes byte-for-byte on single-slide redo.

use super::conversation::lock_db;
use crate::contract::{
    AppError, AppResult, ArtifactDocument, ArtifactExportResult, ArtifactType, SlideDeckSpec,
    SlidePageSpec, SlidesExportOptions,
};
use crate::repo;
use crate::AppState;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use tauri::State;

pub fn hash_slide_page(page: &SlidePageSpec) -> String {
    let mut normalized = page.clone();
    normalized.content_hash.clear();
    let bytes = serde_json::to_vec(&normalized).unwrap_or_default();
    format!("{:x}", Sha256::digest(&bytes))
}

pub fn reorder_deck_slides(mut deck: SlideDeckSpec, ordered_ids: &[String]) -> AppResult<SlideDeckSpec> {
    if ordered_ids.len() != deck.pages.len() {
        return Err(AppError::invalid("排序后的幻灯片数量与原演示文稿不一致"));
    }
    let mut by_id: HashMap<String, SlidePageSpec> = deck
        .pages
        .drain(..)
        .map(|p| (p.id.clone(), p))
        .collect();
    let mut next_pages = Vec::with_capacity(ordered_ids.len());
    for id in ordered_ids {
        let page = by_id
            .remove(id)
            .ok_or_else(|| AppError::invalid(format!("未知或重复的幻灯片 ID：{id}")))?;
        next_pages.push(page);
    }
    deck.slide_ids = ordered_ids.to_vec();
    deck.pages = next_pages;
    Ok(deck)
}

pub fn redo_single_slide_page(
    mut deck: SlideDeckSpec,
    slide_id: &str,
    new_title: String,
    new_notes: Option<String>,
) -> AppResult<SlideDeckSpec> {
    let mut found = false;
    for page in &mut deck.pages {
        if page.content_hash.is_empty() {
            page.content_hash = hash_slide_page(page);
        }
        if page.id == slide_id {
            found = true;
            page.title = new_title.clone();
            if let Some(ref notes) = new_notes {
                page.notes = notes.clone();
            }
            page.slide_revision = page.slide_revision.saturating_add(1);
            page.content_hash = hash_slide_page(page);
        }
    }
    if !found {
        return Err(AppError::not_found(format!("未找到幻灯片 {slide_id}")));
    }
    Ok(deck)
}

#[tauri::command]
pub fn slides_reorder(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    slide_ids: Vec<String>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        Some(&base_version_id),
    )?;
    if doc.r#type != ArtifactType::Slides {
        return Err(AppError::invalid("仅支持对演示文稿类型排序"));
    }
    let deck: SlideDeckSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("演示文稿 JSON 无效：{e}")))?;
    let next = reorder_deck_slides(deck, &slide_ids)?;
    repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
        &artifact_id,
        &base_version_id,
        &serde_json::to_string_pretty(&next)?,
        None,
        "user",
        Some("重排幻灯片顺序（备注与讲稿随页迁移）"),
        None,
        None,
        None,
        None,
        None,
    )
}

pub fn slides_update_page_inner(
    conn: &rusqlite::Connection,
    data_dir: &std::path::Path,
    conversation_id: &str,
    artifact_id: &str,
    base_version_id: &str,
    page: SlidePageSpec,
    theme: Option<String>,
) -> AppResult<ArtifactDocument> {
    let doc = repo::artifact::read_scoped(
        conn,
        data_dir,
        conversation_id,
        artifact_id,
        Some(base_version_id),
    )?;
    if doc.r#type != ArtifactType::Slides {
        return Err(AppError::invalid("仅支持编辑演示文稿类型"));
    }
    let mut deck: SlideDeckSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("演示文稿 JSON 无效：{e}")))?;
    if let Some(t) = theme {
        deck.theme = t;
    }
    let mut updated_page = page;
    if let Some(slot) = deck.pages.iter().find(|p| p.id == updated_page.id) {
        let unchanged = slot.title == updated_page.title
            && slot.notes == updated_page.notes
            && slot.script == updated_page.script
            && slot.shapes == updated_page.shapes;
        if !unchanged {
            updated_page.slide_revision = slot.slide_revision.saturating_add(1);
            updated_page.content_hash = hash_slide_page(&updated_page);
            if let Some(target) = deck.pages.iter_mut().find(|p| p.id == updated_page.id) {
                *target = updated_page;
            }
        }
    } else {
        updated_page.slide_revision = updated_page.slide_revision.saturating_add(1);
        updated_page.content_hash = hash_slide_page(&updated_page);
        deck.slide_ids.push(updated_page.id.clone());
        deck.pages.push(updated_page);
    }

    repo::artifact::update_with_options(
        conn,
        data_dir,
        artifact_id,
        base_version_id,
        &serde_json::to_string_pretty(&deck)?,
        None,
        "user",
        Some("更新幻灯片内容与备注"),
        None,
        None,
        None,
        None,
        None,
    )
}

#[tauri::command]
pub fn slides_update_page(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    page: SlidePageSpec,
    theme: Option<String>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    slides_update_page_inner(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        &base_version_id,
        page,
        theme,
    )
}

#[tauri::command]
pub fn slides_redo_single_page(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    base_version_id: String,
    slide_id: String,
    new_title: String,
    new_notes: Option<String>,
) -> AppResult<ArtifactDocument> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        Some(&base_version_id),
    )?;
    if doc.r#type != ArtifactType::Slides {
        return Err(AppError::invalid("仅支持对演示文稿执行单页重做"));
    }
    let deck: SlideDeckSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("演示文稿 JSON 无效：{e}")))?;
    let next = redo_single_slide_page(deck, &slide_id, new_title, new_notes)?;
    repo::artifact::update_with_options(
        &conn,
        &state.data_dir,
        &artifact_id,
        &base_version_id,
        &serde_json::to_string_pretty(&next)?,
        None,
        "user",
        Some("单页重做（其余页面哈希保持不变）"),
        None,
        None,
        None,
        None,
        None,
    )
}

#[tauri::command]
pub fn artifact_export_pptx(
    state: State<'_, AppState>,
    conversation_id: String,
    artifact_id: String,
    version_id: Option<String>,
    target_path: String,
    options: SlidesExportOptions,
    allow_overwrite: Option<bool>,
) -> AppResult<ArtifactExportResult> {
    let conn = lock_db(&state)?;
    let doc = repo::artifact::read_scoped(
        &conn,
        &state.data_dir,
        &conversation_id,
        &artifact_id,
        version_id.as_deref(),
    )?;
    if doc.r#type != ArtifactType::Slides {
        return Err(AppError::invalid("PPTX 导出仅适用于演示文稿 (slides) 类型作品"));
    }
    let deck: SlideDeckSpec = serde_json::from_str(&doc.content)
        .map_err(|e| AppError::invalid(format!("演示文稿 JSON 无效：{e}")))?;
    crate::export::slides::export_slides_pptx(
        &deck,
        &options,
        &target_path,
        allow_overwrite.unwrap_or(false),
    )
}

#[cfg(test)]
mod e05 {
    use super::*;
    use crate::contract::{ArtifactType, ErrorKind};
    use std::str::FromStr;

    #[test]
    fn gap_slides_artifact_type_and_single_slide_redo_commands() {
        assert!(
            ArtifactType::from_str("slides").is_ok(),
            "RE05 gap: ArtifactType 尚未包含 Slides 演示文稿作品类型，且 commands/slides.rs 尚未实现缩略图排序备注跟随、讲稿隐藏播放与单页重做哈希隔离"
        );
        let mut p1 = SlidePageSpec {
            id: "s1".into(),
            title: "封面".into(),
            shapes: Vec::new(),
            notes: "封面备注".into(),
            script: "讲稿1".into(),
            slide_revision: 1,
            content_hash: String::new(),
        };
        p1.content_hash = hash_slide_page(&p1);
        let mut p2 = SlidePageSpec {
            id: "s2".into(),
            title: "结论".into(),
            shapes: Vec::new(),
            notes: "结论备注".into(),
            script: "讲稿2".into(),
            slide_revision: 1,
            content_hash: String::new(),
        };
        p2.content_hash = hash_slide_page(&p2);
        let orig_p2_hash = p2.content_hash.clone();

        let deck = SlideDeckSpec {
            slide_ids: vec!["s1".into(), "s2".into()],
            theme: "editorial".into(),
            pages: vec![p1, p2],
        };
        let reordered = reorder_deck_slides(deck, &["s2".into(), "s1".into()]).unwrap();
        assert_eq!(reordered.pages[0].id, "s2");
        assert_eq!(reordered.pages[0].notes, "结论备注");

        let redone = redo_single_slide_page(reordered, "s1", "新封面".into(), None).unwrap();
        assert_eq!(redone.pages[0].content_hash, orig_p2_hash);
        assert_eq!(redone.pages[1].slide_revision, 2);
    }

    #[test]
    fn q02r2_09_e05_theme_change_keeps_page_revision_and_hash_and_redo_only_targets_one_page() {
        let conn = crate::repo::test_conn();
        let dir = std::env::temp_dir().join(format!("musecanvas-e05-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conv = crate::repo::conversation::create(&conn, "E05").unwrap();
        let page1 = SlidePageSpec {
            id: "s1".into(),
            title: "封面".into(),
            shapes: Vec::new(),
            notes: "备注1".into(),
            script: "讲稿1".into(),
            slide_revision: 1,
            content_hash: String::new(),
        };
        let mut page2 = SlidePageSpec {
            id: "s2".into(),
            title: "结论".into(),
            shapes: Vec::new(),
            notes: "备注2".into(),
            script: "讲稿2".into(),
            slide_revision: 1,
            content_hash: String::new(),
        };
        page2.content_hash = hash_slide_page(&page2);
        let orig_hash2 = page2.content_hash.clone();
        let deck = SlideDeckSpec {
            slide_ids: vec!["s1".into(), "s2".into()],
            theme: "editorial".into(),
            pages: vec![page1.clone(), page2.clone()],
        };
        let doc = crate::repo::artifact::create(
            &conn,
            &dir,
            &conv.id,
            ArtifactType::Slides,
            "演示",
            &serde_json::to_string(&deck).unwrap(),
            None,
            "user",
            None,
            None,
            None,
            None,
        )
        .unwrap();

        // Changing only theme creates a new artifact version but keeps every page revision/hash identical.
        let themed = slides_update_page_inner(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &doc.version_id,
            page1.clone(),
            Some("warm".into()),
        )
        .unwrap();
        let themed_deck: SlideDeckSpec = serde_json::from_str(&themed.content).unwrap();
        assert_eq!(themed_deck.theme, "warm");
        assert_eq!(themed_deck.pages[0].slide_revision, 1);
        assert_eq!(themed_deck.pages[0].content_hash, page1.content_hash);
        assert_eq!(themed_deck.pages[1].slide_revision, 1);
        assert_eq!(themed_deck.pages[1].content_hash, orig_hash2);

        // Saving notes for page 1 bumps only page 1's revision and preserves page 2 hash.
        let edited = slides_update_page_inner(
            &conn,
            &dir,
            &conv.id,
            &doc.id,
            &themed.version_id,
            SlidePageSpec {
                notes: "更新后的备注".into(),
                ..themed_deck.pages[0].clone()
            },
            Some("warm".into()),
        )
        .unwrap();
        let edited_deck: SlideDeckSpec = serde_json::from_str(&edited.content).unwrap();
        assert_eq!(edited_deck.pages[0].slide_revision, 2);
        assert_eq!(edited_deck.pages[1].slide_revision, 1);
        assert_eq!(edited_deck.pages[1].content_hash, orig_hash2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn command_state(state: &AppState) -> State<'_, AppState> {
        assert_eq!(
            std::mem::size_of::<State<'_, AppState>>(),
            std::mem::size_of::<&AppState>()
        );
        // SAFETY: `tauri::State` is a single-field wrapper around `&T`; tests invoke commands
        // directly without a Tauri runtime.
        unsafe { std::mem::transmute::<&AppState, State<'_, AppState>>(state) }
    }

    fn page(id: &str, title: &str) -> SlidePageSpec {
        SlidePageSpec {
            id: id.into(),
            title: title.into(),
            shapes: Vec::new(),
            notes: format!("{title}备注"),
            script: format!("{title}讲稿"),
            slide_revision: 1,
            content_hash: String::new(),
        }
    }

    fn deck_with(pages: Vec<SlidePageSpec>) -> SlideDeckSpec {
        SlideDeckSpec {
            slide_ids: pages.iter().map(|p| p.id.clone()).collect(),
            theme: "editorial".into(),
            pages,
        }
    }

    #[test]
    fn slide_helpers_reject_bad_order_unknown_ids_and_missing_redo_targets() {
        let deck = deck_with(vec![page("s1", "一"), page("s2", "二")]);
        let err = reorder_deck_slides(deck.clone(), &["s1".into()]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        let err = reorder_deck_slides(deck.clone(), &["s1".into(), "s1".into()]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("未知或重复"));
        let err = reorder_deck_slides(deck.clone(), &["s1".into(), "missing".into()]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        let err = redo_single_slide_page(deck.clone(), "missing", "x".into(), None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound);

        // Redo fills empty hashes for untouched pages and updates notes when supplied.
        let mut target = page("s1", "一");
        target.slide_revision = u32::MAX;
        let deck = deck_with(vec![target, page("s2", "二")]);
        let redone =
            redo_single_slide_page(deck, "s1", "新标题".into(), Some("新备注".into())).unwrap();
        assert_eq!(redone.pages[0].title, "新标题");
        assert_eq!(redone.pages[0].notes, "新备注");
        assert_eq!(redone.pages[0].slide_revision, u32::MAX);
        assert!(!redone.pages[0].content_hash.is_empty());
        assert!(!redone.pages[1].content_hash.is_empty());
        assert_eq!(redone.pages[1].notes, "二备注");
    }

    #[test]
    fn slides_commands_cover_reorder_update_redo_pptx_and_error_branches() {
        let dir = std::env::temp_dir().join(format!("mc-slides-cmd-{}", crate::repo::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::repo::test_conn();
        let state = AppState::new_with_data_dir(
            conn,
            std::sync::Arc::new(crate::contract::InMemoryCredentialStore::new()),
            dir.clone(),
        )
        .unwrap();
        let conv = {
            let conn = state.db.lock().unwrap();
            crate::repo::conversation::create(&conn, "Slides commands").unwrap()
        };
        let markdown = {
            let conn = state.db.lock().unwrap();
            crate::repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Markdown,
                "Markdown",
                "# hi",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let invalid_json = {
            let conn = state.db.lock().unwrap();
            crate::repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Slides,
                "Broken",
                "{bad json",
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let mut p1 = page("s1", "封面");
        p1.content_hash = hash_slide_page(&p1);
        let mut p2 = page("s2", "结论");
        p2.content_hash = hash_slide_page(&p2);
        let deck = deck_with(vec![p1.clone(), p2.clone()]);
        let slides = {
            let conn = state.db.lock().unwrap();
            crate::repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Slides,
                "演示",
                &serde_json::to_string(&deck).unwrap(),
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };

        // Reorder command errors for wrong type / invalid JSON / bad ids, then succeeds.
        assert_eq!(
            slides_reorder(
                command_state(&state),
                conv.id.clone(),
                markdown.id.clone(),
                markdown.version_id.clone(),
                vec!["s1".into()],
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert_eq!(
            slides_reorder(
                command_state(&state),
                conv.id.clone(),
                invalid_json.id.clone(),
                invalid_json.version_id.clone(),
                vec!["s1".into()],
            )
            .unwrap_err()
            .kind,
            ErrorKind::Invalid
        );
        assert!(slides_reorder(
            command_state(&state),
            conv.id.clone(),
            slides.id.clone(),
            slides.version_id.clone(),
            vec!["missing".into(), "s2".into()],
        )
        .is_err());
        let reordered = slides_reorder(
            command_state(&state),
            conv.id.clone(),
            slides.id.clone(),
            slides.version_id.clone(),
            vec!["s2".into(), "s1".into()],
        )
        .unwrap();
        let reordered_deck: SlideDeckSpec = serde_json::from_str(&reordered.content).unwrap();
        assert_eq!(reordered_deck.pages[0].id, "s2");
        assert_eq!(reordered_deck.slide_ids, vec!["s2".to_string(), "s1".to_string()]);

        // Update page command errors then updates existing page and appends a new page.
        assert!(slides_update_page(
            command_state(&state),
            conv.id.clone(),
            markdown.id.clone(),
            markdown.version_id.clone(),
            p1.clone(),
            None,
        )
        .is_err());
        assert!(slides_update_page(
            command_state(&state),
            conv.id.clone(),
            invalid_json.id.clone(),
            invalid_json.version_id.clone(),
            p1.clone(),
            None,
        )
        .is_err());
        let updated = slides_update_page(
            command_state(&state),
            conv.id.clone(),
            slides.id.clone(),
            reordered.version_id.clone(),
            SlidePageSpec {
                notes: "更新备注".into(),
                ..reordered_deck.pages[1].clone()
            },
            Some("warm".into()),
        )
        .unwrap();
        let updated_deck: SlideDeckSpec = serde_json::from_str(&updated.content).unwrap();
        assert_eq!(updated_deck.theme, "warm");
        assert_eq!(updated_deck.pages[1].notes, "更新备注");
        assert_eq!(updated_deck.pages[1].slide_revision, 2);
        let mut appended_page = page("s3", "附录");
        appended_page.content_hash = String::new();
        let appended = slides_update_page(
            command_state(&state),
            conv.id.clone(),
            slides.id.clone(),
            updated.version_id.clone(),
            appended_page,
            None,
        )
        .unwrap();
        let appended_deck: SlideDeckSpec = serde_json::from_str(&appended.content).unwrap();
        assert_eq!(appended_deck.pages.len(), 3);
        assert_eq!(appended_deck.slide_ids.last().map(String::as_str), Some("s3"));
        assert_eq!(appended_deck.pages[2].slide_revision, 2);
        assert!(!appended_deck.pages[2].content_hash.is_empty());

        // Redo command errors then updates only the targeted slide and preserves other hashes.
        let untouched_hash = appended_deck.pages[1].content_hash.clone();
        assert!(slides_redo_single_page(
            command_state(&state),
            conv.id.clone(),
            markdown.id.clone(),
            markdown.version_id.clone(),
            "s1".into(),
            "x".into(),
            None,
        )
        .is_err());
        assert!(slides_redo_single_page(
            command_state(&state),
            conv.id.clone(),
            invalid_json.id.clone(),
            invalid_json.version_id.clone(),
            "s1".into(),
            "x".into(),
            None,
        )
        .is_err());
        assert_eq!(
            slides_redo_single_page(
                command_state(&state),
                conv.id.clone(),
                slides.id.clone(),
                appended.version_id.clone(),
                "missing".into(),
                "x".into(),
                None,
            )
            .unwrap_err()
            .kind,
            ErrorKind::NotFound
        );
        let redone = slides_redo_single_page(
            command_state(&state),
            conv.id.clone(),
            slides.id.clone(),
            appended.version_id.clone(),
            "s2".into(),
            "重做结论".into(),
            Some("重做备注".into()),
        )
        .unwrap();
        let redone_deck: SlideDeckSpec = serde_json::from_str(&redone.content).unwrap();
        assert_eq!(redone_deck.pages[1].content_hash, untouched_hash);
        assert_eq!(redone_deck.pages[0].title, "重做结论");
        assert_eq!(redone_deck.pages[0].notes, "重做备注");
        assert_eq!(redone_deck.pages[0].slide_revision, 2);

        // PPTX export command errors for wrong type / invalid JSON, then writes a real archive.
        assert!(artifact_export_pptx(
            command_state(&state),
            conv.id.clone(),
            markdown.id.clone(),
            None,
            dir.join("bad.pptx").to_string_lossy().into_owned(),
            SlidesExportOptions {
                page_size: "16:9".into(),
                shapes: Vec::new(),
                notes_mode: "notes".into(),
                font_map: Default::default(),
            },
            None,
        )
        .is_err());
        assert!(artifact_export_pptx(
            command_state(&state),
            conv.id.clone(),
            invalid_json.id.clone(),
            None,
            dir.join("bad-json.pptx").to_string_lossy().into_owned(),
            SlidesExportOptions {
                page_size: "16:9".into(),
                shapes: Vec::new(),
                notes_mode: "notes".into(),
                font_map: Default::default(),
            },
            None,
        )
        .is_err());

        let mut export_page = redone_deck.pages[0].clone();
        export_page.shapes.push(crate::contract::SlideShapeSpec {
            id: "shape-1".into(),
            kind: "rect".into(),
            x: 1.0,
            y: 2.0,
            width: 30.0,
            height: 20.0,
            text: Some("文本".into()),
            rasterized: true,
        });
        let export_deck = SlideDeckSpec {
            pages: vec![export_page],
            slide_ids: vec!["s2".into()],
            ..redone_deck
        };
        let export_doc = {
            let conn = state.db.lock().unwrap();
            crate::repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Slides,
                "导出演示",
                &serde_json::to_string(&export_deck).unwrap(),
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let out_path = dir.join("deck.pptx").to_string_lossy().into_owned();
        let exported = artifact_export_pptx(
            command_state(&state),
            conv.id.clone(),
            export_doc.id.clone(),
            Some(export_doc.version_id.clone()),
            out_path.clone(),
            SlidesExportOptions {
                page_size: "4:3".into(),
                shapes: Vec::new(),
                notes_mode: "notes".into(),
                font_map: Default::default(),
            },
            Some(true),
        )
        .unwrap();
        assert_eq!(
            std::fs::canonicalize(&exported.path).unwrap(),
            std::fs::canonicalize(&out_path).unwrap()
        );
        assert!(std::path::Path::new(&out_path).exists());
        assert!(exported.warnings.iter().any(|w| w.contains("栅格化")));

        let empty_doc = {
            let conn = state.db.lock().unwrap();
            crate::repo::artifact::create(
                &conn,
                &dir,
                &conv.id,
                ArtifactType::Slides,
                "空演示",
                &serde_json::to_string(&SlideDeckSpec {
                    slide_ids: Vec::new(),
                    theme: "editorial".into(),
                    pages: Vec::new(),
                })
                .unwrap(),
                None,
                "user",
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        assert!(artifact_export_pptx(
            command_state(&state),
            conv.id.clone(),
            empty_doc.id.clone(),
            None,
            dir.join("empty.pptx").to_string_lossy().into_owned(),
            SlidesExportOptions {
                page_size: "16:9".into(),
                shapes: Vec::new(),
                notes_mode: "none".into(),
                font_map: Default::default(),
            },
            None,
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
