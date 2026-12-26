//! Values that are needed for seconds or minutes, by whichever copy gets the next request:
//! encrypted with the master key, bound to their name and their end, and swept away. And
//! how often something was done in the last minute, in all copies together.
use crate::{error::Result, state::now, store::Store};
use rusqlite::{OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

fn bound(name: &str, expires_at: i64) -> String {
    serde_json::json!(["short_lived", name, expires_at]).to_string()
}
impl Store {
    pub fn keep<T: Serialize>(&self, name: &str, value: &T, expires_at: i64) -> Result<()> {
        let value = self.encrypt(value, &bound(name, expires_at))?;
        self.db.lock()?.execute_alone(
            "INSERT INTO short_lived(name,value,expires_at) VALUES(?,?,?) ON CONFLICT(name) DO UPDATE SET value=excluded.value,expires_at=excluded.expires_at",
            params![name, value, expires_at],
        )?;
        Ok(())
    }
    pub fn kept<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        self.short_lived(
            "SELECT value,expires_at FROM short_lived WHERE name=?",
            name,
        )
    }
    /// When the value ends that is kept under `name`; 0 when there is none.
    pub fn kept_until(&self, name: &str) -> Result<i64> {
        Ok(self.db.lock()?.query_row(
            "SELECT COALESCE(MAX(expires_at),0) FROM short_lived WHERE name=? AND expires_at>?",
            params![name, now()],
            |r| r.get(0),
        )?)
    }
    /// Take it away. Only one caller, in any copy, gets it.
    pub fn take<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        self.short_lived(
            "DELETE FROM short_lived WHERE name=? RETURNING value,expires_at",
            name,
        )
    }
    fn short_lived<T: DeserializeOwned>(&self, sql: &str, name: &str) -> Result<Option<T>> {
        let row: Option<(String, i64)> = self
            .db
            .lock()?
            .query_row(sql, [name], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        row.filter(|(_, expires_at)| *expires_at > now())
            .map(|(value, expires_at)| self.decrypt(&value, &bound(name, expires_at)))
            .transpose()
    }
    /// How many values with this beginning are kept.
    pub fn count_kept(&self, prefix: &str) -> Result<i64> {
        Ok(self.db.lock()?.query_row(
            "SELECT COUNT(*) FROM short_lived WHERE substr(name,1,length(CAST(?1 AS TEXT)))=?1 AND expires_at>?2",
            params![prefix, now()],
            |r| r.get(0),
        )?)
    }
    /// Whether this caller is the one to do timed work `name`. Nobody else gets it for
    /// `seconds`, also when this copy stops halfway.
    pub fn claim(&self, name: &str, seconds: i64) -> Result<bool> {
        Ok(self.db.lock()?.execute_alone(
            "INSERT INTO short_lived(name,value,expires_at) VALUES(?1,'',unixepoch()+?2) ON CONFLICT(name) DO UPDATE SET expires_at=excluded.expires_at WHERE short_lived.expires_at<=unixepoch()",
            params![format!("work:{name}"), seconds],
        )? == 1)
    }
    /// Count one use of `name`, unless it was used `limit` times in the last 60 seconds.
    /// The minute before counts for the part of it that is still in those 60 seconds.
    pub fn within_limit(&self, name: &str, limit: i64) -> Result<bool> {
        let now = now();
        Ok(self.db.lock()?.execute_alone(
            "INSERT INTO limits(name,minute,used) SELECT CAST(?1 AS TEXT),CAST(?2 AS BIGINT),1 WHERE (SELECT COALESCE(MAX(used),0) FROM limits WHERE name=?1 AND minute=CAST(?2 AS BIGINT)-1)*CAST(?3 AS BIGINT)/60+(SELECT COALESCE(MAX(used),0) FROM limits WHERE name=?1 AND minute=CAST(?2 AS BIGINT))<CAST(?4 AS BIGINT) ON CONFLICT(name,minute) DO UPDATE SET used=limits.used+1",
            params![name, now / 60, 60 - now % 60, limit],
        )? == 1)
    }
    pub fn sweep(&self) -> Result<()> {
        let db = self.db.lock()?;
        db.execute_alone("DELETE FROM short_lived WHERE expires_at<=unixepoch()", [])?;
        db.execute_alone("DELETE FROM limits WHERE minute<unixepoch()/60-2", [])?;
        Ok(())
    }
}
