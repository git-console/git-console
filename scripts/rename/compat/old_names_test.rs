/// NEX-7: for one release the old `NGT_*` names still work, and the log
/// says which old name was read. A new name wins over its old one.
#[test]
fn old_variable_names_still_work_for_one_release() {
    let sb = Sandbox::new("old-names");
    let old = sb.root.join("old");
    let out = Command::new(env!("CARGO_BIN_EXE_zzrename"))
        .args(["doctor", "--json"])
        .env_clear()
        .envs(windows_env())
        .env("HOME", &sb.root)
        .env("NGT_CONFIG_DIR", old.join("config"))
        .env("NGT_CACHE_DIR", old.join("cache"))
        .env("NGT_STATE_DIR", old.join("state"))
        .env("ZZRENAME_CACHE_DIR", sb.root.join("cache"))
        .env("NGT_READ_ONLY", "1")
        .env("ZZRENAME_READ_ONLY", "0")
        .env("PATH", sb.root.join("empty-bin"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let path = |k: &str| v["paths"][k].as_str().unwrap_or_default().to_owned();
    assert!(
        path("config_file").starts_with(&old.join("config").display().to_string()),
        "{v}"
    );
    assert_eq!(
        path("cache_dir"),
        sb.root.join("cache").display().to_string(),
        "{v}"
    );
    assert_eq!(
        v["config"]["read_only"], true,
        "an old name turns read-only on: {v}"
    );
    let log: String = std::fs::read_dir(old.join("state/logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    assert!(log.contains("NGT_STATE_DIR is an old name"), "{log}");
    assert!(!log.contains("NGT_CACHE_DIR"), "the new name won: {log}");
}
