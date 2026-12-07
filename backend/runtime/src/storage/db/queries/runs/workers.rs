//! Bounded worker-tree reads for run inspection views.
use crate::storage::db::Database;

/// Caller attempts share a conversation; siblings of a worker never enter its subtree.
const DESCENDANTS: &str = "with recursive callers(id,previous_run_id,chat_id) as (select id,previous_run_id,chat_id from agent_runs where id=$1 union select r.id,r.previous_run_id,r.chat_id from agent_runs r join callers c on r.id=c.previous_run_id and r.chat_id=c.chat_id), descendants(id) as (select id from agent_runs where parent_run_id in (select id from callers) union select r.id from agent_runs r join descendants d on r.parent_run_id=d.id or r.previous_run_id=d.id)";

const STARTED_AT: &str = "(select e.created_at from agent_run_events e where e.run_id=r.id
    and case when json_valid(e.event_json) then json_extract(e.event_json,'$.type') end='run_started'
    order by e.sequence limit 1)";

pub async fn is_descendant(
    database: &Database,
    caller: &str,
    worker: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::QueryBuilder::new(DESCENDANTS)
        .push(" select exists(select 1 from descendants where id=$2)")
        .build_query_scalar()
        .bind(caller)
        .bind(worker)
        .fetch_one(database.pool())
        .await?)
}

#[derive(sqlx::FromRow)]
pub struct WorkerDetails {
    pub run_id: String,
    pub status: String,
    pub started_at: Option<String>,
    pub last_activity: String,
    pub summary: Option<String>,
    pub total: i64,
}

pub async fn descendants(
    database: &Database,
    caller: &str,
    limit: i64,
    offset: i64,
) -> anyhow::Result<Vec<WorkerDetails>> {
    Ok(sqlx::QueryBuilder::new(DESCENDANTS).push(format!(" select count(*) over() as total,r.id as run_id,r.lifecycle_status as status,{STARTED_AT} as started_at,coalesce((select created_at from agent_run_events where run_id=r.id order by sequence desc limit 1),r.updated_at) as last_activity,case when r.lifecycle_status in ('completed','failed','cancelled','interrupted') then substr(coalesce(r.error,(select content from worker_results where run_id=r.id),(select content from root_reports where child_run_id=r.id),(select content from messages where chat_id=r.chat_id and role='assistant' order by id desc limit 1)),1,240) end as summary from agent_runs r join descendants d on d.id=r.id order by case when r.lifecycle_status in ('queued','running','cancelling') then 0 else 1 end,last_activity desc,r.rowid desc limit $2 offset $3")).build_query_as()
        .bind(caller).bind(limit).bind(offset).fetch_all(database.pool()).await?)
}

/// `(run_id, chat_id, parent_run_id, depth, request_json, lifecycle_status, phase,
/// error, created_at, started_at, ended_at, root_run_id)`; times are Unix seconds.
pub type WorkerRow = (
    String,
    i64,
    Option<String>,
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    String,
);

pub async fn latest_root_run(database: &Database, chat_id: i64) -> anyhow::Result<Option<String>> {
    let q = "select coalesce(root_run_id,id) from agent_runs where chat_id=$1 order by created_at desc,id desc limit 1";
    Ok({
        let p = database.pool();
        sqlx::query_scalar(q)
            .bind(chat_id)
            .fetch_optional(p)
            .await?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn listing_prioritizes_live_workers_over_completed_history() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let db = &fixture.database;
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status) values('root',1,'{}','running','running')").execute(db.pool()).await.unwrap();
        for n in 0..33 {
            let state = if n == 32 { "running" } else { "completed" };
            sqlx::query("insert into agent_runs(id,chat_id,parent_run_id,root_run_id,request_json,status,lifecycle_status) values($1,1,'root','root','{}',$2,$2)")
                .bind(format!("worker-{n}")).bind(state).execute(db.pool()).await.unwrap();
        }
        sqlx::query("insert into worker_results(run_id,content) select id,$1 from agent_runs where parent_run_id='root'")
            .bind("雪".repeat(64 * 1024)).execute(db.pool()).await.unwrap();
        let rows = descendants(db, "root", 32, 0).await.unwrap();
        assert_eq!(rows.len(), 32);
        assert_eq!(rows[0].total, 33);
        assert!(rows
            .iter()
            .skip(1)
            .all(|row| row.summary.as_ref().unwrap().chars().count() == 240));
        assert_eq!(rows[0].run_id, "worker-32");
        assert_eq!(rows[1].run_id, "worker-31");
    }

    #[tokio::test]
    async fn continued_worker_append_touches_chat_and_keeps_text() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let db = &fixture.database;
        sqlx::query("update chats set updated_at='2000-01-01' where id=1")
            .execute(db.pool())
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        super::super::children::insert_message(&mut tx, 1, "continued 日本語\r\n")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let messages = crate::storage::db::queries::conversations::load_chat(db, 1)
            .await
            .unwrap();
        assert_eq!(messages.last().unwrap().content, "continued 日本語\r\n");
        let updated: String = sqlx::query_scalar("select updated_at from chats where id=1")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_ne!(updated, "2000-01-01");
    }

    #[tokio::test]
    async fn inspection_keeps_recorded_worker_timing_after_reopen() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let db = &fixture.database;
        crate::storage::db::test_support::seed_user(db, "owner").await;
        sqlx::query("insert into agent_runs(id,chat_id,parent_run_id,root_run_id,depth,request_json,status,lifecycle_status,phase,created_at) values
            ('root',1,null,null,0,'{\"prompt\":\"root\",\"chat_id\":1,\"execution_principal\":\"owner\"}','running','running','provider','2000-01-01 00:00:00'),
            ('past',1,'root','root',1,'{\"prompt\":\"past\",\"chat_id\":1,\"execution_principal\":\"owner\"}','completed','completed','terminal','2000-01-01 00:00:00'),
            ('active',1,'root','root',1,'{\"prompt\":\"active\",\"chat_id\":1,\"execution_principal\":\"owner\"}','running','running','provider','2000-01-01 00:00:00')")
            .execute(db.pool()).await.unwrap();
        sqlx::query("insert into agent_run_events(run_id,sequence,event_json,created_at) values
            ('past',1,'{\"type\":\"run_started\",\"parent_run_id\":\"root\",\"depth\":1}','2000-01-01 00:00:10'),
            ('past',2,'{\"type\":\"run_completed\"}','2000-01-01 00:00:35')")
            .execute(db.pool()).await.unwrap();
        let read = |tree: kanto_contracts::runs::workers::WorkerTree| {
            assert_eq!(tree.workers.len(), 3);
            assert!(tree.workers.iter().all(|w| w.root_run_id == "root"));
            let past = tree.workers.iter().find(|w| w.run_id == "past").unwrap();
            assert_eq!(past.created_at, Some(946684800));
            assert_eq!(past.started_at, Some(946684810));
            assert_eq!(past.ended_at, Some(946684835));
            let active = tree.workers.iter().find(|w| w.run_id == "active").unwrap();
            assert_eq!((active.started_at, active.ended_at), (None, None));
        };
        use crate::runs::workers::inspect;
        read(inspect(db, "owner", 1).await.unwrap());
        db.pool().close().await;
        let reopened = Database::connect(&format!(
            "sqlite://{}",
            fixture.root.join("fixture.sqlite3").display()
        ))
        .await
        .unwrap();
        read(inspect(&reopened, "owner", 1).await.unwrap());
        assert!(inspect(&reopened, "another-owner", 1).await.is_err());
    }

    #[tokio::test]
    async fn inspection_keeps_finished_and_live_workers_from_previous_turns() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let database = &fixture.database;
        sqlx::query("insert into chats(id,title) values(2,'old worker'),(3,'finished worker'),(4,'live worker'),(5,'unrelated root'),(6,'unrelated worker')")
            .execute(database.pool()).await.unwrap();
        for (id, chat, parent, root, previous, state) in [
            ("old", 1, None, "old", None, "completed"),
            ("r1", 1, None, "r1", None, "completed"),
            ("r2", 1, None, "r2", Some("r1"), "queued"),
            ("old-done", 2, Some("old"), "old", None, "completed"),
            ("old-live", 2, Some("old"), "old", None, "running"),
            ("r1-done", 3, Some("r1"), "r1", None, "completed"),
            ("r1-live", 4, Some("r1"), "r1", None, "running"),
            ("unrelated", 5, None, "unrelated", None, "running"),
            (
                "unrelated-worker",
                6,
                Some("unrelated"),
                "unrelated",
                None,
                "running",
            ),
        ] {
            sqlx::query("insert into agent_runs(id,chat_id,parent_run_id,root_run_id,previous_run_id,depth,request_json,status,lifecycle_status,phase) values($1,$2,$3,$4,$5,$6,'{}',$7,$7,$7)")
                .bind(id).bind(chat).bind(parent).bind(root).bind(previous)
                .bind(i64::from(parent.is_some())).bind(state)
                .execute(database.pool()).await.unwrap();
        }
        let (rows, more) = worker_rows(database, "r2").await.unwrap();
        assert!(!more);
        let ids = rows
            .iter()
            .map(|row| row.0.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            ids,
            ["old", "old-done", "old-live", "r1", "r1-done", "r1-live", "r2"]
                .into_iter()
                .collect()
        );
        assert!(rows
            .iter()
            .take(3)
            .all(|row| matches!(row.5.as_str(), "queued" | "running")));
        assert!(rows.iter().skip(3).all(|row| row.5 == "completed"));
        std::fs::remove_dir_all(fixture.root).unwrap();
    }
}

pub async fn worker_rows(
    database: &Database,
    root: &str,
) -> anyhow::Result<(Vec<WorkerRow>, bool)> {
    // Keep linked attempts and workers from other turns in the same chat,
    // even when a newer turn did not delegate. Within the bound, keep active
    // work and the newest completed work first.
    // Use lifecycle events, not creation or last activity, for execution times.
    let mut rows: Vec<WorkerRow> = sqlx::QueryBuilder::new(DESCENDANTS)
        .push(format!(" , priority_page as (
            select * from agent_runs where id in (select id from callers union select id from descendants)
                or coalesce(root_run_id,id) in (select distinct coalesce(w.root_run_id,w.id) from agent_runs w
                    join agent_runs root on root.id=coalesce(w.root_run_id,w.id)
                    where root.chat_id=(select chat_id from agent_runs where id=$1) and w.parent_run_id is not null)
            order by case when lifecycle_status in ('queued','running','cancelling') then 0 else 1 end,created_at desc,id desc limit 257
        ), ranked as (
            select *, row_number() over (order by case when lifecycle_status in ('queued','running','cancelling') then 0 else 1 end,created_at desc,id desc) as priority
            from priority_page
        )
        select r.id,r.chat_id,r.parent_run_id,r.depth,r.request_json,r.lifecycle_status,r.phase,r.error,
            unixepoch(r.created_at),
            unixepoch({STARTED_AT}),
            case when r.lifecycle_status in ('completed','failed','cancelled','interrupted') then
                (select unixepoch(e.created_at) from agent_run_events e where e.run_id=r.id
                    and case when json_valid(e.event_json) then json_extract(e.event_json,'$.type') end=('run_'||r.lifecycle_status)
                    order by e.sequence desc limit 1)
            end,
            coalesce(r.root_run_id,r.id)
            from ranked r
            order by (r.priority=257),case when r.lifecycle_status in ('queued','running','cancelling') then 0 else 1 end,r.depth,r.created_at,r.id"))
        .build_query_as().bind(root).fetch_all(database.pool()).await?;
    // The lookahead stays last regardless of the display order of the kept rows.
    let more = rows.len() > 256;
    rows.truncate(256);
    Ok((rows, more))
}
