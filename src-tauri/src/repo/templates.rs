//! RB05 · 本地模板、安全参数替换与导入导出测试占位模块（测试阶段仅 cfg(test)）。

#[cfg(test)]
mod b05 {
    use crate::repo::test_conn;

    #[test]
    fn gap_local_templates_table_and_safe_param_substitution() {
        let conn = test_conn();
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='local_templates')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            exists,
            "RB05 gap: 缺少 local_templates 表与禁止表达式执行的安全参数替换/导入导出引擎 (schemaVersion/params/defaults/assetHashes)"
        );
    }
}
