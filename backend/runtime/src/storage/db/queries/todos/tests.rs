use super::*;
use kanto_contracts::todos::{parse, TodoStatus};
use serde_json::json;

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    let pool = database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("create table chats (id integer primary key, title text not null)")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into chats(id,title) values(7,'Chat'),(8,'Fork')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("create table messages (id integer primary key autoincrement, chat_id integer not null, content text not null, tool_name text, tool_success integer, tool_presentation_json text)")
        .execute(pool)
        .await
        .unwrap();
    migrate_chat_todos(&database).await.unwrap();
    database
}

#[tokio::test]
async fn saves_replaces_clears_and_forks_a_list() {
    let database = database().await;
    let chat = 7;
    assert!(load_todos(&database, chat).await.unwrap().is_empty());

    let first = parse(&json!({"todos":[{"content":"a","status":"pending"}]})).unwrap();
    save_todos(&database, chat, &first).await.unwrap();
    let second = parse(&json!({"todos":[
        {"content":"a","status":"completed"},
        {"content":"b","status":"blocked","reason":"needs a key"}
    ]}))
    .unwrap();
    save_todos(&database, chat, &second).await.unwrap();
    assert_eq!(load_todos(&database, chat).await.unwrap(), second);

    save_todos(&database, chat, &[]).await.unwrap();
    assert!(load_todos(&database, chat).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_fork_takes_the_list_its_copied_transcript_ends_with() {
    let database = database().await;
    let pool = database.sqlite_pool().unwrap();
    // The fork has the first write only; the source's later write was not copied.
    for (name, ok, todos) in [
        ("todo_write", 1, json!([{"content":"a","status":"pending"}])),
        (
            "todo_write",
            0,
            json!([{"content":"failed","status":"pending"}]),
        ),
    ] {
        sqlx::query("insert into messages(chat_id,tool_name,tool_success,content,tool_presentation_json) values(8,$1,$2,$3,$4)")
            .bind(name)
            .bind(ok)
            .bind(todos.to_string())
            .bind(json!({"arguments": {"todos": "<1 items>"}}).to_string())
            .execute(pool)
            .await
            .unwrap();
    }
    let mut tx = database.transaction().await.unwrap();
    rebuild_todos(&mut tx, 8).await.unwrap();
    tx.commit().await.unwrap();
    let list = load_todos(&database, 8).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].content, "a");
    assert_eq!(list[0].status, TodoStatus::Pending);
}
