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
    use crate::contract::ArtifactType;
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
}
