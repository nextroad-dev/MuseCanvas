//! Per-database admission for background work and whole-dataset maintenance.
//! Registration and maintenance acquisition share one critical section, closing
//! the check-idle/start-request race. Guards may cross async suspension points.

use crate::contract::{AppError, AppResult};
use rusqlite::Connection;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[derive(Default)]
struct Admission {
    active: usize,
    maintaining: bool,
}

type Gate = Mutex<Admission>;
static GATES: OnceLock<Mutex<HashMap<usize, Weak<Gate>>>> = OnceLock::new();

fn gate(database: &Arc<Mutex<Connection>>) -> AppResult<Arc<Gate>> {
    let key = Arc::as_ptr(database) as usize;
    let mut gates = GATES.get_or_init(|| Mutex::new(HashMap::new())).lock()
        .map_err(|_| AppError::internal("maintenance registry lock poisoned"))?;
    gates.retain(|_, value| value.strong_count() > 0);
    if let Some(existing) = gates.get(&key).and_then(Weak::upgrade) { return Ok(existing); }
    let created = Arc::new(Mutex::new(Admission::default()));
    gates.insert(key, Arc::downgrade(&created));
    Ok(created)
}

pub struct OperationGuard(Arc<Gate>);
pub struct MaintenanceGuard(Arc<Gate>);

pub fn begin_operation(database: &Arc<Mutex<Connection>>) -> AppResult<OperationGuard> {
    let gate = gate(database)?;
    {
        let mut state = gate.lock().map_err(|_| AppError::internal("maintenance lock poisoned"))?;
        if state.maintaining {
            return Err(AppError::invalid("正在恢复或维护本地数据，请稍后重试"));
        }
        state.active += 1;
    }
    Ok(OperationGuard(gate))
}

pub fn begin_maintenance(database: &Arc<Mutex<Connection>>) -> AppResult<MaintenanceGuard> {
    let gate = gate(database)?;
    {
        let mut state = gate.lock().map_err(|_| AppError::internal("maintenance lock poisoned"))?;
        if state.maintaining || state.active > 0 {
            return Err(AppError::invalid("当前有正在运行的任务，请等待完成或取消后再恢复备份"));
        }
        state.maintaining = true;
    }
    Ok(MaintenanceGuard(gate))
}

impl Drop for OperationGuard {
    fn drop(&mut self) { if let Ok(mut state) = self.0.lock() { state.active = state.active.saturating_sub(1); } }
}
impl Drop for MaintenanceGuard {
    fn drop(&mut self) { if let Ok(mut state) = self.0.lock() { state.maintaining = false; } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_is_atomic_scoped_and_released_on_drop() {
        let db = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
        let other = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
        let operation = begin_operation(&db).unwrap();
        assert!(begin_maintenance(&db).is_err());
        let other_maintenance = begin_maintenance(&other).unwrap();
        drop(operation);
        let maintenance = begin_maintenance(&db).unwrap();
        assert!(begin_operation(&db).is_err());
        assert!(begin_maintenance(&db).is_err());
        drop(maintenance);
        assert!(begin_operation(&db).is_ok());
        drop(other_maintenance);
    }
}
