use rusqlite::{params, Connection};
use std::time::Instant;
fn id(i: u64) -> [u8; 16] { let mut b = [0u8; 16]; b[8..].copy_from_slice(&i.to_be_bytes()); b }
fn pct(v: &mut Vec<f64>, p: f64) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[((v.len() as f64 - 1.0) * p) as usize] }
fn main() {
    let n: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(100_000);
    let path = std::env::temp_dir().join("pcs_spike_rq.db");
    for s in ["", "-wal", "-shm"] { let _ = std::fs::remove_file(format!("{}{}", path.display(), s)); }
    let t = Instant::now();
    let mut c = Connection::open(&path).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
      CREATE TABLE file_assets(id BLOB PRIMARY KEY, folder_id BLOB NOT NULL, name TEXT NOT NULL, name_norm TEXT NOT NULL, ext TEXT, size INTEGER, status INTEGER NOT NULL);
      CREATE INDEX idx_list ON file_assets(folder_id,status,name_norm,id);
      CREATE VIRTUAL TABLE asset_search USING fts5(name, ext, content='file_assets', content_rowid='rowid');").unwrap();
    let ver: String = c.query_row("select sqlite_version()", [], |r| r.get(0)).unwrap();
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
    drop(c);
    let size = std::fs::metadata(&path).unwrap().len() as f64 / 1048576.0;
    let t_open = Instant::now();
    let c = Connection::open(&path).unwrap();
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
    println!("rusqlite sqlite={} rows={} insert={:.2}s fts_build={:.2}s db={:.1}MiB open+first_query={:.1}ms list_p50={:.3}ms list_p95={:.3}ms fts_p50={:.3}ms fts_p95={:.3}ms setup_total={:.2}s",
      ver, n, ins, fts, size, open, pct(&mut lat.clone(), 0.5), pct(&mut lat, 0.95), pct(&mut fl.clone(), 0.5), pct(&mut fl, 0.95), t.elapsed().as_secs_f64());
}
