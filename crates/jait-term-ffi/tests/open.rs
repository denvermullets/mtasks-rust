use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{mpsc, Arc, Mutex};

use jait_term_ffi::terminal_thread::Owner;
use jait_term_ffi::{SecretStore, SecretStoreError, TermCore, TermListener};

/// The in-memory secret store the tests (and later tickets' tests) use.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, Vec<u8>>>);

impl SecretStore for MemorySecrets {
    fn get(&self, host_id: String) -> Result<Option<Vec<u8>>, SecretStoreError> {
        Ok(self.0.lock().unwrap().get(&host_id).cloned())
    }
    fn put(&self, host_id: String, secret: Vec<u8>) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().insert(host_id, secret);
        Ok(())
    }
    fn delete(&self, host_id: String) -> Result<(), SecretStoreError> {
        self.0.lock().unwrap().remove(&host_id);
        Ok(())
    }
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("jait-term-ffi-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn a_fresh_dir_opens_and_lists_no_hosts() {
    let dir = temp_dir("fresh").join("nested");
    let core = TermCore::new(dir.to_string_lossy().into(), Arc::new(MemorySecrets::default())).unwrap();
    assert!(core.hosts().is_empty());
    assert!(dir.is_dir());
}

#[test]
fn paired_hosts_come_back_after_reopening() {
    let dir = temp_dir("reopen");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("term-hosts.json"),
        r#"[{"host_id":"h1","name":"Studio Mac","tailnet_name":"studio.tail1234.ts.net","paired_at":1700000000,"last_connected":null}]"#,
    )
    .unwrap();
    let core = TermCore::new(dir.to_string_lossy().into(), Arc::new(MemorySecrets::default())).unwrap();
    let hosts = core.hosts();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].name, "Studio Mac");
    assert_eq!(hosts[0].tailnet_name, "studio.tail1234.ts.net");
    assert_eq!(hosts[0].last_connected, None);
}

#[test]
fn a_corrupt_host_list_is_a_storage_error() {
    let dir = temp_dir("corrupt");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("term-hosts.json"), "not json").unwrap();
    let err = TermCore::new(dir.to_string_lossy().into(), Arc::new(MemorySecrets::default())).err().unwrap();
    assert!(err.to_string().starts_with("storage:"), "{err}");
}

#[test]
fn the_secret_store_round_trips() {
    let s = MemorySecrets::default();
    s.put("h".into(), vec![1, 2]).unwrap();
    assert_eq!(s.get("h".into()).unwrap(), Some(vec![1, 2]));
    s.delete("h".into()).unwrap();
    assert_eq!(s.get("h".into()).unwrap(), None);
}

struct Collect(Mutex<mpsc::Sender<Option<String>>>);
impl TermListener for Collect {
    fn on_changes(&self, _: Vec<jait_term_ffi::TermChange>) {
        let _ = self.0.lock().unwrap().send(std::thread::current().name().map(String::from));
    }
}

#[test]
fn a_listener_can_be_set_and_cleared() {
    let dir = temp_dir("listener");
    let core = TermCore::new(dir.to_string_lossy().into(), Arc::new(MemorySecrets::default())).unwrap();
    let (tx, _rx) = mpsc::channel();
    core.set_listener(Some(Arc::new(Collect(Mutex::new(tx)))));
    core.set_listener(None);
}

#[test]
fn a_not_send_value_lives_on_its_own_thread() {
    // Rc is !Send, like libghostty-vt's Terminal.
    let owner = Owner::spawn("term-test", || Rc::new(std::cell::Cell::new(1u32))).unwrap();
    let name = owner.with(|v| { v.set(v.get() + 1); std::thread::current().name().map(String::from) }).unwrap();
    assert_eq!(name.as_deref(), Some("term-test"));
    assert_eq!(owner.with(|v| v.get()), Some(2));
}
