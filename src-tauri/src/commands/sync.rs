//! RF08 · 自选跨设备端到端加密同步测试模块（测试阶段仅 cfg(test)）。

#[cfg(test)]
mod f08 {
    use crate::repo::test_conn;

    #[test]
    fn regression_default_database_has_zero_sync_endpoints_configured() {
        let conn = test_conn();
        let endpoint = crate::repo::settings::get(&conn, "sync.endpoint").unwrap();
        assert!(endpoint.is_none());
    }

    #[test]
    fn gap_opt_in_encrypted_sync_tables_and_tombstone_conflict_engine() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sync_projects')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RF08 gap: 缺少 sync_projects / sync_cursors / sync_tombstones 表及客户端加密同步引擎（默认关闭、逐项过滤、双版冲突保留、离线暂停与远端删除回执核验）"
        );
    }
}
