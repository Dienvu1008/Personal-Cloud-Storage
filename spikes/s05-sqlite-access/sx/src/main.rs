use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, ConnectOptions};
use std::str::FromStr;
use std::time::Instant;
fn id(i: u64) -> Vec<u8> { let mut b = vec![0u8; 16]; b[8..].copy_from_slice(&i.to_be_bytes()); b }
fn pct(v: &mut Vec<f64>, p: f64) -> f64 { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); v[((v.len() as f64 - 1.0) * p) as usize] }
#[tokio::main]
async fn main() {
    let n: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(100_000);
    let path = std::env::temp_dir().join("pcs_spike_sx.db");
    for s in ["", "-wal", "-shm"] { let _ = std::fs::remove_file(format!("{}{}", path.display(), s)); }
    let t = Instant::now();
    let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display())).unwrap()
        .create_if_missing(true).journal_mode(SqliteJournalMode::Wal).synchronous(SqliteSynchronous::Full).foreign_keys(true)
        .disable_statement_logging();
    let pool = SqlitePoolOptions::new().max_connections(4).connect_with(opts.clone()).await.unwrap();
    for s in ["CREATE TABLE file_assets(id BLOB PRIMARY KEY, folder_id BLOB NOT NULL, name TEXT NOT NULL, name_norm TEXT NOT NULL, ext TEXT, size INTEGER, status INTEGER NOT NULL)",
      "CREATE INDEX idx_list ON file_assets(folder_id,status,name_norm,id)",
      "CREATE VIRTUAL TABLE asset_search USING fts5(name, ext, content='file_assets', content_rowid='rowid')"] { sqlx::query(s).execute(&pool).await.unwrap(); }
    let ver: String = sqlx::query("select sqlite_version()").fetch_one(&pool).await.unwrap().get(0);
    let t_ins = Instant::now();
    { let mut tx = pool.begin().await.unwrap();
      for i in 0..n { let name = format!("report_{:07}_{}", i, ["alpha","beta","gamma","delta"][(i % 4) as usize]);
        sqlx::query("INSERT INTO file_assets(id,folder_id,name,name_norm,ext,size,status) VALUES(?1,?2,?3,?4,?5,?6,0)")
          .bind(id(i)).bind(id(i % 100)).bind(&name).bind(name.to_lowercase()).bind("pdf").bind((i * 37 % 1_000_000) as i64)
          .execute(&mut *tx).await.unwrap(); }
      tx.commit().await.unwrap(); }
    let ins = t_ins.elapsed().as_secs_f64();
    let t_fts = Instant::now();
    sqlx::query("INSERT INTO asset_search(rowid,name,ext) SELECT rowid,name,ext FROM file_assets").execute(&pool).await.unwrap();
    let fts = t_fts.elapsed().as_secs_f64();
    pool.close().await;
    let size = std::fs::metadata(&path).unwrap().len() as f64 / 1048576.0;
    let t_open = Instant::now();
    let pool = SqlitePoolOptions::new().max_connections(4).connect_with(opts).await.unwrap();
    let _: i64 = sqlx::query("select count(*) from file_assets where folder_id=?1").bind(id(5)).fetch_one(&pool).await.unwrap().get(0);
    let open = t_open.elapsed().as_secs_f64() * 1000.0;
    let mut lat = vec![];
    for k in 0..500u64 { let t = Instant::now();
        let rows = sqlx::query("SELECT id,name FROM file_assets WHERE folder_id=?1 AND status=0 AND (name_norm,id) > (?2,?3) ORDER BY name_norm,id LIMIT 100")
          .bind(id(k % 100)).bind("report_0000500").bind(id(0)).fetch_all(&pool).await.unwrap();
        assert!(!rows.is_empty() || n < 1000); lat.push(t.elapsed().as_secs_f64() * 1000.0); }
    let mut fl = vec![];
    for _ in 0..200 { let t = Instant::now();
        let r = sqlx::query("SELECT rowid FROM asset_search WHERE asset_search MATCH ?1 LIMIT 50").bind("gamma* report*").fetch_all(&pool).await.unwrap();
        assert!(!r.is_empty()); fl.push(t.elapsed().as_secs_f64() * 1000.0); }
    println!("sqlx     sqlite={} rows={} insert={:.2}s fts_build={:.2}s db={:.1}MiB open+first_query={:.1}ms list_p50={:.3}ms list_p95={:.3}ms fts_p50={:.3}ms fts_p95={:.3}ms setup_total={:.2}s",
      ver, n, ins, fts, size, open, pct(&mut lat.clone(), 0.5), pct(&mut lat, 0.95), pct(&mut fl.clone(), 0.5), pct(&mut fl, 0.95), t.elapsed().as_secs_f64());
}
