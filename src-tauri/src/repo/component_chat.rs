use crate::contract::AppResult;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
pub fn history(conn: &Connection, aid: &str, cid: &str) -> AppResult<Value> {
    history_at(conn, aid, cid, None)
}
pub fn history_at(
    conn: &Connection,
    aid: &str,
    cid: &str,
    version: Option<&str>,
) -> AppResult<Value> {
    let mut stmt=conn.prepare("SELECT question,answer,version_id FROM component_chat_turns t
        JOIN artifact_versions v ON t.version_id=v.id
        WHERE t.artifact_id=?1 AND component_id=?2 AND
        (?3 IS NULL OR (v.created_at,v.id) <= (SELECT created_at,id FROM artifact_versions WHERE id=?3 AND artifact_id=?1))
        ORDER BY seq DESC LIMIT 12")?;
    let mut turns=stmt.query_map(params![aid,cid,version],|r|Ok(json!({"question":r.get::<_,String>(0)?,"answer":r.get::<_,String>(1)?,"versionId":r.get::<_,String>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    turns.reverse();
    Ok(Value::Array(turns))
}
pub fn append(conn: &Connection, aid: &str, cid: &str, q: &str, a: &str, v: &str) -> AppResult<()> {
    conn.execute("INSERT INTO component_chat_turns(artifact_id,component_id,version_id,question,answer) VALUES (?1,?2,?3,?4,?5)",params![aid,cid,v,q,a])?;
    Ok(())
}

#[cfg(test)]
mod c02 {
    #[test]
    fn gap_visual_node_ops_lock_duplicate_resize_and_cycle_guard() {
        let prod = include_str!("component_chat.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            prod.contains("fn apply_visual_node_ops") && prod.contains("locked"),
            "RC02 gap: repo/component_chat.rs 缺少节点拖排/调尺寸/复制生成新 ID/删除/锁定及环形嵌套拒绝逻辑"
        );
    }
}

#[cfg(test)]
mod c03 {
    use crate::repo::test_conn;

    #[test]
    fn gap_region_annotations_and_transactional_batch_proposal_decisions() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='artifact_region_annotations')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RC03 gap: 缺少 artifact_region_annotations 表及同一基版事务分项接受/拒绝/保留与过期冲突校验逻辑"
        );
    }
}
