//! Spike S-05b (Windows only): SQLCipher via rusqlite `bundled-sqlcipher` with OpenSSL from vcpkg.
//! Throwaway spike code, not production. The key below is a fixed TEST key. Never reuse it.
//!
//! Usage: spike-s05b <plain|cipher> <rows>

use rusqlite::{backup::Backup, params, Connection};
use std::io::Read;
use std::time::{Duration, Instant};

// Static OpenSSL (vcpkg x64-windows-static-md) needs these Windows system libraries. Found by the first link attempt:
// crypt32 (Cert*), advapi32 (Crypt*, event log), user32 (window station, MessageBox), ws2_32 (sockets).
#[cfg(all(windows, feature = "cipher"))]
#[link(name = "crypt32")]
#[link(name = "advapi32")]
#[link(name = "user32")]
#[link(name = "ws2_32")]
extern "C" {}

const TEST_KEY_HEX: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";
const WRONG_KEY_HEX: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

fn id(i: u64) -> [u8; 16] { let mut b = [0u8; 16]; b[8..].copy_from_slice(&i.to_be_bytes()); b }
fn pct(v: &mut Vec<f64>, p: f64) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[((v.len() as f64 - 1.0) * p) as usize] }
fn header_is_plain_sqlite(path: &std::path::Path) -> bool {
    let mut b = [0u8; 16];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut b)).ok();
    &b == b"SQLite format 3\0"
}
fn set_key(c: &Connection, hex: &str) { c.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";")).unwrap(); }
fn rm(path: &std::path::Path) { for s in ["", "-wal", "-shm"] { let _ = std::fs::remove_file(format!("{}{}", path.display(), s)); } }

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("plain");
    let n: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(100_000);
    let cipher = mode == "cipher";
    let dir = std::env::temp_dir().join("pcs_spike_s05b");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{mode}.db"));
    rm(&path);

    let t = Instant::now();
    let mut c = Connection::open(&path).unwrap();
    if cipher { set_key(&c, TEST_KEY_HEX); }
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
      CREATE TABLE file_assets(id BLOB PRIMARY KEY, folder_id BLOB NOT NULL, name TEXT NOT NULL, name_norm TEXT NOT NULL, ext TEXT, size INTEGER, status INTEGER NOT NULL);
      CREATE INDEX idx_list ON file_assets(folder_id,status,name_norm,id);
      CREATE VIRTUAL TABLE asset_search USING fts5(name, ext, content='file_assets', content_rowid='rowid');").unwrap();
    let ver: String = c.query_row("select sqlite_version()", [], |r| r.get(0)).unwrap();
    let cver: String = if cipher { c.query_row("PRAGMA cipher_version", [], |r| r.get(0)).unwrap_or_else(|_| "unavailable".into()) } else { "n/a".into() };

    let t_ins = Instant::now();
    { let tx = c.transaction().unwrap();
      { let mut st = tx.prepare("INSERT INTO file_assets(id,folder_id,name,name_norm,ext,size,status) VALUES(?1,?2,?3,?4,?5,?6,0)").unwrap();
        for i in 0..n { let name = format!("report_{:07}_{}", i, ["alpha","beta","gamma","delta"][(i % 4) as usize]);
          st.execute(params![&id(i)[..], &id(i % 100)[..], &name, name.to_lowercase(), "pdf", (i * 37 % 1_000_000) as i64]).unwrap(); } }
      tx.commit().unwrap(); }
    let ins = t_ins.elapsed().as_secs_f64();
    let t_fts = Instant::now();
    c.execute("INSERT INTO asset_search(rowid,name,ext) SELECT rowid,name,ext FROM file_assets", []).unwrap();
    let fts = t_fts.elapsed().as_secs_f64();
    let t_ic = Instant::now();
    let ic: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    let ic_s = t_ic.elapsed().as_secs_f64();
    drop(c);
    let size = std::fs::metadata(&path).unwrap().len() as f64 / 1048576.0;
    let plain_header = header_is_plain_sqlite(&path);

    let t_open = Instant::now();
    let c = Connection::open(&path).unwrap();
    if cipher { set_key(&c, TEST_KEY_HEX); }
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    let _: i64 = c.query_row("select count(*) from file_assets where folder_id=?1", params![&id(5)[..]], |r| r.get(0)).unwrap();
    let open = t_open.elapsed().as_secs_f64() * 1000.0;
    let mut lat = vec![];
    let mut st = c.prepare("SELECT id,name FROM file_assets WHERE folder_id=?1 AND status=0 AND (name_norm,id) > (?2,?3) ORDER BY name_norm,id LIMIT 100").unwrap();
    for k in 0..500u64 { let t = Instant::now(); let f = id(k % 100);
        let rows: Vec<String> = st.query_map(params![&f[..], "report_0000500", &id(0)[..]], |r| r.get::<_, String>(1)).unwrap().map(|x| x.unwrap()).collect();
        assert!(!rows.is_empty() || n < 1000); lat.push(t.elapsed().as_secs_f64() * 1000.0); }
    let mut fl = vec![];
    let mut fs = c.prepare("SELECT rowid FROM asset_search WHERE asset_search MATCH ?1 LIMIT 50").unwrap();
    for _ in 0..200 { let t = Instant::now(); let r: Vec<i64> = fs.query_map(params!["gamma* report*"], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect(); assert!(!r.is_empty()); fl.push(t.elapsed().as_secs_f64() * 1000.0); }
    drop(st); drop(fs);

    println!("RESULT mode={mode} sqlite={ver} sqlcipher={cver} rows={n} insert={ins:.2}s fts_build={fts:.2}s integrity_check={ic}({ic_s:.2}s) db={size:.1}MiB header_is_plain_sqlite={plain_header} open+first_query={open:.1}ms list_p50={:.3}ms list_p95={:.3}ms fts_p50={:.3}ms fts_p95={:.3}ms setup_total={:.2}s",
        pct(&mut lat.clone(), 0.5), pct(&mut lat, 0.95), pct(&mut fl.clone(), 0.5), pct(&mut fl, 0.95), t.elapsed().as_secs_f64());

    if !cipher { println!("plain mode: encryption checks skipped"); return; }

    // ---- Encryption behavior checks ----
    // 1. Wrong key and missing key must fail, not return data.
    let wrong = Connection::open(&path).unwrap(); set_key(&wrong, WRONG_KEY_HEX);
    let wrong_res = wrong.query_row("select count(*) from file_assets", [], |r| r.get::<_, i64>(0));
    println!("CHECK wrong key rejected: {}", wrong_res.is_err());
    let nokey = Connection::open(&path).unwrap();
    let nokey_res = nokey.query_row("select count(*) from file_assets", [], |r| r.get::<_, i64>(0));
    println!("CHECK missing key rejected: {}", nokey_res.is_err());

    // 2. Online backup API keeps the copy encrypted.
    let bpath = dir.join("backup_cipher.db"); rm(&bpath);
    let t_b = Instant::now();
    { let mut dst = Connection::open(&bpath).unwrap(); set_key(&dst, TEST_KEY_HEX);
      let b = Backup::new(&c, &mut dst).unwrap(); b.run_to_completion(1000, Duration::from_millis(0), None).unwrap(); }
    let backup_s = t_b.elapsed().as_secs_f64();
    let chk = Connection::open(&bpath).unwrap(); set_key(&chk, TEST_KEY_HEX);
    let cnt: i64 = chk.query_row("select count(*) from file_assets", [], |r| r.get(0)).unwrap();
    println!("CHECK backup API: {backup_s:.2}s rows={cnt} header_is_plain_sqlite={} (false means encrypted)", header_is_plain_sqlite(&bpath));
    drop(chk);

    // 3. VACUUM INTO on an encrypted database: is the output encrypted?
    let vpath = dir.join("vacuum_into.db"); rm(&vpath);
    let vres = c.execute_batch(&format!("VACUUM INTO '{}'", vpath.display().to_string().replace('\'', "''")));
    println!("CHECK VACUUM INTO: ok={} header_is_plain_sqlite={}", vres.is_ok(), if vpath.exists() { header_is_plain_sqlite(&vpath).to_string() } else { "no file".into() });

    // 4. Plain -> encrypted migration with sqlcipher_export.
    let ppath = dir.join("migrate_plain.db"); let epath = dir.join("migrate_enc.db"); rm(&ppath); rm(&epath);
    { let p = Connection::open(&ppath).unwrap();
      p.execute_batch("CREATE TABLE file_assets(id BLOB PRIMARY KEY, name TEXT);").unwrap();
      let tx = p.unchecked_transaction().unwrap();
      for i in 0..n { tx.execute("INSERT INTO file_assets VALUES(?1,?2)", params![&id(i)[..], format!("f{i}")]).unwrap(); }
      tx.commit().unwrap();
      let t_m = Instant::now();
      p.execute_batch(&format!("ATTACH DATABASE '{}' AS enc KEY \"x'{TEST_KEY_HEX}'\"; SELECT sqlcipher_export('enc'); DETACH DATABASE enc;", epath.display().to_string().replace('\'', "''"))).unwrap();
      println!("CHECK plain->encrypted sqlcipher_export: {:.2}s", t_m.elapsed().as_secs_f64()); }
    let e = Connection::open(&epath).unwrap(); set_key(&e, TEST_KEY_HEX);
    let ec: i64 = e.query_row("select count(*) from file_assets", [], |r| r.get(0)).unwrap();
    println!("CHECK migrated rows={ec} header_is_plain_sqlite={}", header_is_plain_sqlite(&epath));

    // 5. Rekey cost.
    let t_r = Instant::now();
    c.execute_batch(&format!("PRAGMA rekey = \"x'{WRONG_KEY_HEX}'\";")).unwrap();
    println!("CHECK PRAGMA rekey on {n} rows: {:.2}s", t_r.elapsed().as_secs_f64());
    let after: i64 = c.query_row("select count(*) from file_assets", [], |r| r.get(0)).unwrap();
    println!("CHECK readable after rekey: rows={after}");
}
