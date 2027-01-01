use crate::models::{ConnectionConfig, DbDriver};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, backup::Backup};
use std::path::Path;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupDirection {
    Backup,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgBackupFormat {
    Custom,
    PlainSql,
    Tar,
    Directory,
}

impl PgBackupFormat {
    pub const ALL: [PgBackupFormat; 4] = [
        PgBackupFormat::Custom,
        PgBackupFormat::PlainSql,
        PgBackupFormat::Tar,
        PgBackupFormat::Directory,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            PgBackupFormat::Custom => "Custom (.dump / -Fc)",
            PgBackupFormat::PlainSql => "Plain SQL (.sql / -Fp)",
            PgBackupFormat::Tar => "Tar (.tar / -Ft)",
            PgBackupFormat::Directory => "Directory (-Fd)",
        }
    }

    pub fn flag(&self) -> &'static str {
        match self {
            PgBackupFormat::Custom => "c",
            PgBackupFormat::PlainSql => "p",
            PgBackupFormat::Tar => "t",
            PgBackupFormat::Directory => "d",
        }
    }

    pub fn default_ext(&self) -> &'static str {
        match self {
            PgBackupFormat::Custom => "dump",
            PgBackupFormat::PlainSql => "sql",
            PgBackupFormat::Tar => "tar",
            PgBackupFormat::Directory => "dir",
        }
    }
}

#[derive(Debug, Clone)]
pub struct BackupRequest {
    pub direction: BackupDirection,
    pub path: String,
    pub pg_format: PgBackupFormat,
    pub schema_only: bool,
    pub data_only: bool,
    pub clean_drop: bool,
    pub no_owner: bool,
    pub mongo_gzip: bool,
    pub custom_binary: String,
}

impl Default for BackupRequest {
    fn default() -> Self {
        Self {
            direction: BackupDirection::Backup,
            path: String::new(),
            pg_format: PgBackupFormat::Custom,
            schema_only: false,
            data_only: false,
            clean_drop: false,
            no_owner: true,
            mongo_gzip: true,
            custom_binary: String::new(),
        }
    }
}

pub fn build_command_preview(config: &ConnectionConfig, req: &BackupRequest) -> Result<(String, Vec<String>, Vec<(String, String)>)> {
    let path = req.path.trim();
    if path.is_empty() {
        bail!("Specify a backup/restore file or directory path first.");
    }

    match config.driver {
        DbDriver::Postgres | DbDriver::CockroachDb => {
            let port = if config.port == 0 {
                config.driver.default_port()
            } else {
                config.port
            };
            let mut env = Vec::new();
            if !config.password.is_empty() {
                env.push(("PGPASSWORD".to_string(), config.password.clone()));
            }
            match req.direction {
                BackupDirection::Backup => {
                    let bin = if req.custom_binary.trim().is_empty() {
                        "pg_dump".to_string()
                    } else {
                        req.custom_binary.trim().to_string()
                    };
                    let mut args = vec![
                        "-h".into(),
                        config.host.trim().to_string(),
                        "-p".into(),
                        port.to_string(),
                        "-F".into(),
                        req.pg_format.flag().to_string(),
                        "-f".into(),
                        path.to_string(),
                    ];
                    if !config.username.trim().is_empty() {
                        args.push("-U".into());
                        args.push(config.username.trim().to_string());
                    }
                    if req.schema_only {
                        args.push("--schema-only".into());
                    }
                    if req.data_only {
                        args.push("--data-only".into());
                    }
                    if req.clean_drop {
                        args.push("--clean".into());
                        args.push("--if-exists".into());
                    }
                    if req.no_owner {
                        args.push("--no-owner".into());
                    }
                    args.push(config.database.trim().to_string());
                    Ok((bin, args, env))
                }
                BackupDirection::Restore => {
                    let is_plain_sql = req.pg_format == PgBackupFormat::PlainSql
                        || path.to_ascii_lowercase().ends_with(".sql");
                    if is_plain_sql {
                        let bin = if req.custom_binary.trim().is_empty() {
                            "psql".to_string()
                        } else {
                            req.custom_binary.trim().to_string()
                        };
                        let mut args = vec![
                            "-h".into(),
                            config.host.trim().to_string(),
                            "-p".into(),
                            port.to_string(),
                            "-v".into(),
                            "ON_ERROR_STOP=1".into(),
                            "-f".into(),
                            path.to_string(),
                        ];
                        if !config.username.trim().is_empty() {
                            args.push("-U".into());
                            args.push(config.username.trim().to_string());
                        }
                        args.push(config.database.trim().to_string());
                        Ok((bin, args, env))
                    } else {
                        let bin = if req.custom_binary.trim().is_empty() {
                            "pg_restore".to_string()
                        } else {
                            req.custom_binary.trim().to_string()
                        };
                        let mut args = vec![
                            "-h".into(),
                            config.host.trim().to_string(),
                            "-p".into(),
                            port.to_string(),
                            "-d".into(),
                            config.database.trim().to_string(),
                        ];
                        if !config.username.trim().is_empty() {
                            args.push("-U".into());
                            args.push(config.username.trim().to_string());
                        }
                        if req.clean_drop {
                            args.push("--clean".into());
                            args.push("--if-exists".into());
                        }
                        if req.no_owner {
                            args.push("--no-owner".into());
                        }
                        args.push(path.to_string());
                        Ok((bin, args, env))
                    }
                }
            }
        }
        DbDriver::MongoDb => {
            let port = if config.port == 0 { 27017 } else { config.port };
            let use_archive = !Path::new(path).is_dir() && !path.ends_with('/');
            match req.direction {
                BackupDirection::Backup => {
                    let bin = if req.custom_binary.trim().is_empty() {
                        "mongodump".to_string()
                    } else {
                        req.custom_binary.trim().to_string()
                    };
                    let mut args = Vec::new();
                    if config.host.starts_with("mongodb") {
                        args.push(format!("--uri={}", config.host.trim()));
                    } else {
                        args.push("--host".into());
                        args.push(config.host.trim().to_string());
                        args.push("--port".into());
                        args.push(port.to_string());
                        if !config.username.trim().is_empty() {
                            args.push("--username".into());
                            args.push(config.username.trim().to_string());
                            args.push("--password".into());
                            args.push(config.password.clone());
                            args.push("--authenticationDatabase".into());
                            args.push("admin".into());
                        }
                    }
                    if !config.database.trim().is_empty() {
                        args.push("--db".into());
                        args.push(config.database.trim().to_string());
                    }
                    if req.mongo_gzip {
                        args.push("--gzip".into());
                    }
                    if use_archive {
                        args.push(format!("--archive={path}"));
                    } else {
                        args.push(format!("--out={path}"));
                    }
                    Ok((bin, args, Vec::new()))
                }
                BackupDirection::Restore => {
                    let bin = if req.custom_binary.trim().is_empty() {
                        "mongorestore".to_string()
                    } else {
                        req.custom_binary.trim().to_string()
                    };
                    let mut args = Vec::new();
                    if config.host.starts_with("mongodb") {
                        args.push(format!("--uri={}", config.host.trim()));
                    } else {
                        args.push("--host".into());
                        args.push(config.host.trim().to_string());
                        args.push("--port".into());
                        args.push(port.to_string());
                        if !config.username.trim().is_empty() {
                            args.push("--username".into());
                            args.push(config.username.trim().to_string());
                            args.push("--password".into());
                            args.push(config.password.clone());
                            args.push("--authenticationDatabase".into());
                            args.push("admin".into());
                        }
                    }
                    if req.clean_drop {
                        args.push("--drop".into());
                    }
                    if req.mongo_gzip {
                        args.push("--gzip".into());
                    }
                    if use_archive {
                        args.push(format!("--archive={path}"));
                    } else {
                        args.push(path.to_string());
                    }
                    Ok((bin, args, Vec::new()))
                }
            }
        }
        DbDriver::Sqlite => Ok((
            "sqlite-online-backup".into(),
            vec![config.database.clone(), path.to_string()],
            Vec::new(),
        )),
        other => bail!(
            "Integrated backup/restore currently supports PostgreSQL (pg_dump/pg_restore), MongoDB (mongodump/mongorestore), and SQLite (.backup), not {}.",
            other.display_name()
        ),
    }
}

pub async fn run_backup_or_restore(config: ConnectionConfig, req: BackupRequest) -> Result<String> {
    if req.direction == BackupDirection::Restore && config.read_only {
        bail!("Target connection '{}' is marked Read-Only; cannot restore into it.", config.name);
    }

    if config.driver == DbDriver::Sqlite {
        let src_or_dst_db = config.database.trim().to_string();
        if src_or_dst_db.is_empty() || src_or_dst_db == ":memory:" {
            bail!("SQLite .backup requires a file-backed SQLite database path.");
        }
        let backup_path = req.path.trim().to_string();
        if backup_path.is_empty() {
            bail!("Backup file path cannot be empty.");
        }
        let dir = req.direction;
        return tokio::task::spawn_blocking(move || {
            let (from_path, to_path) = match dir {
                BackupDirection::Backup => (src_or_dst_db, backup_path),
                BackupDirection::Restore => (backup_path, src_or_dst_db),
            };
            if let Some(parent) = Path::new(&to_path).parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            let src = Connection::open(&from_path)
                .with_context(|| format!("Failed to open source SQLite file '{from_path}'"))?;
            let mut dst = Connection::open(&to_path)
                .with_context(|| format!("Failed to open destination SQLite file '{to_path}'"))?;
            let backup = Backup::new(&src, &mut dst)?;
            backup.run_to_completion(100, Duration::from_millis(10), None)?;
            Ok(match dir {
                BackupDirection::Backup => format!("SQLite .backup completed -> {to_path}"),
                BackupDirection::Restore => format!("SQLite restore completed -> {to_path}"),
            })
        })
        .await?;
    }

    let (bin, args, envs) = build_command_preview(&config, &req)?;
    if req.direction == BackupDirection::Backup {
        if let Some(parent) = Path::new(req.path.trim()).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
    }

    let mut cmd = Command::new(&bin);
    cmd.args(&args);
    for (k, v) in envs {
        cmd.env(k, v);
    }

    let out = cmd.output().await.with_context(|| {
        format!("Failed to launch '{bin}'. Ensure PostgreSQL/MongoDB client tools are installed and on PATH.")
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if !out.status.success() {
        bail!("{bin} exited with {}: {stderr}", out.status);
    }
    let summary = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("{bin} completed successfully -> {}", req.path.trim())
    };
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    #[tokio::test]
    async fn sqlite_online_backup_and_restore_roundtrip() {
        let src_path = std::env::temp_dir().join(format!("bkp_src_{}.db", uuid::Uuid::new_v4()));
        let bkp_path = std::env::temp_dir().join(format!("bkp_file_{}.db", uuid::Uuid::new_v4()));

        let mut cfg = ConnectionConfig::new(DbDriver::Sqlite);
        cfg.database = src_path.to_string_lossy().to_string();

        db::sqlite::execute_query(
            &cfg,
            "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT); INSERT INTO t VALUES (1, 'snap');",
            false,
            None,
        )
        .await
        .unwrap();

        let req = BackupRequest {
            direction: BackupDirection::Backup,
            path: bkp_path.to_string_lossy().to_string(),
            ..Default::default()
        };
        let msg = run_backup_or_restore(cfg.clone(), req).await.unwrap();
        assert!(msg.contains("completed"));
        assert!(bkp_path.exists());

        // Mutate original then restore from backup
        db::sqlite::execute_query(&cfg, "DELETE FROM t;", false, None)
            .await
            .unwrap();
        let restore_req = BackupRequest {
            direction: BackupDirection::Restore,
            path: bkp_path.to_string_lossy().to_string(),
            ..Default::default()
        };
        run_backup_or_restore(cfg.clone(), restore_req).await.unwrap();
        let res = db::sqlite::execute_query(&cfg, "SELECT v FROM t", true, None)
            .await
            .unwrap();
        assert_eq!(res.rows.len(), 1);
        assert_eq!(res.rows[0][0].display(), "snap");

        let _ = std::fs::remove_file(src_path);
        let _ = std::fs::remove_file(bkp_path);
    }

    #[test]
    fn builds_pg_and_mongo_backup_commands() {
        let mut pg = ConnectionConfig::new(DbDriver::Postgres);
        pg.host = "db.example.com".into();
        pg.database = "appdb".into();
        pg.username = "postgres".into();
        let req = BackupRequest {
            direction: BackupDirection::Backup,
            path: "/tmp/appdb.dump".into(),
            pg_format: PgBackupFormat::Custom,
            ..Default::default()
        };
        let (bin, args, _) = build_command_preview(&pg, &req).unwrap();
        assert_eq!(bin, "pg_dump");
        assert!(args.contains(&"-Fc".to_string()) || (args.contains(&"-F".to_string()) && args.contains(&"c".to_string())));

        let mut mg = ConnectionConfig::new(DbDriver::MongoDb);
        mg.database = "orders".into();
        let mreq = BackupRequest {
            direction: BackupDirection::Restore,
            path: "/tmp/orders.gz".into(),
            clean_drop: true,
            ..Default::default()
        };
        let (mbin, margs, _) = build_command_preview(&mg, &mreq).unwrap();
        assert_eq!(mbin, "mongorestore");
        assert!(margs.contains(&"--drop".to_string()));
    }
}
