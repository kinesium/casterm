//! What both kinds of database answer. Postgres is asked where `CASTERM_TEST_POSTGRES` has the address of an empty one.

use casterm_proto::database::{Cell, Rows};

use super::*;

/// A project with a file that has a SQLite database, or that names the Postgres of the tests.
struct Desk {
    _folder: tempfile::TempDir,
    project: Project,
    databases: Databases,
}

const NAME: Option<&str> = None;

impl Desk {
    fn new(env: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let project = Project { root: folder.path().join("project"), folder: folder.path().join("kept") };
        std::fs::create_dir_all(&project.root).unwrap();
        match env {
            Some(address) => std::fs::write(project.root.join(".env"), format!("DATABASE_URL={address}\n")).unwrap(),
            None => drop(
                rusqlite::Connection::open(project.root.join("app.db"))
                    .unwrap()
                    .execute_batch("PRAGMA user_version = 1"),
            ),
        }
        Self { _folder: folder, project, databases: Databases::default() }
    }

    async fn run(&self, sql: &str) -> Result<Rows> {
        self.databases.run(&self.project, NAME, sql, 0).await
    }

    async fn look(&self, sql: &str) -> Result<Rows> {
        self.databases.look(&self.project, NAME, sql).await
    }

    async fn set_up(&self) {
        for statement in [
            "DROP TABLE IF EXISTS orders",
            "DROP TABLE IF EXISTS users",
            "CREATE TABLE users (id integer PRIMARY KEY, name text NOT NULL, note text)",
            "CREATE TABLE orders (id integer PRIMARY KEY, user_id integer REFERENCES users (id), total numeric DEFAULT 0)",
            "INSERT INTO users (id, name) VALUES (1, 'Ana'), (2, 'Bo''b')",
            "INSERT INTO orders (id, user_id, total) VALUES (1, 1, 9.5)",
        ] {
            self.run(statement).await.unwrap();
        }
    }
}

fn texts(rows: &Rows) -> Vec<Vec<Option<&str>>> {
    rows.rows.iter().map(|row| row.iter().map(Cell::text).collect()).collect()
}

/// Every kind of database the tests can reach.
fn desks() -> Vec<Desk> {
    let postgres = std::env::var("CASTERM_TEST_POSTGRES").ok();
    let mut desks = vec![Desk::new(None)];
    desks.extend(postgres.map(|address| Desk::new(Some(&address))));
    desks
}

/// In one test, since they share the one Postgres there is.
#[tokio::test(flavor = "multi_thread")]
async fn a_database_answers_and_is_changed() {
    for desk in desks() {
        desk.set_up().await;
        knows_what_there_is(&desk).await;
        rows_say_where_they_are_from(&desk).await;
        pages_follow_one_another(&desk).await;
        who_only_looks_changes_nothing(&desk).await;
        changes_are_made_together_or_not_at_all(&desk).await;
    }
}

async fn knows_what_there_is(desk: &Desk) {
    let tables = desk.databases.tables(&desk.project, NAME, false).await.unwrap();
    let names: Vec<_> = tables.iter().map(|table| table.name.as_str()).collect();
    assert_eq!(names, ["orders", "users"]);
    let columns: Vec<_> =
        tables[0].columns.iter().map(|it| (it.name.as_str(), it.is_key, it.refers_to.as_deref())).collect();
    assert_eq!(columns, [("id", true, None), ("user_id", false, Some("users.id")), ("total", false, None)]);
    assert!(tables[0].columns[2].is_given && !tables[1].columns[1].is_nullable && tables[1].columns[2].is_nullable);
}

async fn rows_say_where_they_are_from(desk: &Desk) {
    assert!(desk.run("select 1; select 2").await.is_err());
    let rows = desk.run("select name as who, id, 1 + 1 as two, note from users order by id; -- all").await.unwrap();
    assert_eq!(texts(&rows)[1], [Some("Bo'b"), Some("2"), Some("2"), None]);
    let source = rows.source.unwrap();
    let columns: Vec<_> = source.columns.iter().map(Option::as_deref).collect();
    assert_eq!((source.table.as_str(), &columns[..]), ("users", &[Some("name"), Some("id"), None, Some("note")][..]));
    // Without their key, or from two tables, rows cannot be told apart.
    for sql in ["select name from users", "select users.id, orders.id from users join orders on user_id = users.id"] {
        assert_eq!(desk.run(sql).await.unwrap().source, None, "{sql}");
    }
    let error = desk.run("select *\nfrom nothing").await.unwrap_err().to_string();
    assert!(error.contains("nothing"), "{error}");
    assert_eq!(desk.run("update users set note = 'x' where id = 2").await.unwrap().count, Some(1));
}

async fn pages_follow_one_another(desk: &Desk) {
    let many =
        "with recursive n(i) as (select 1 union all select i + 1 from n where i < 450) select i from n order by i";
    let mut read = Vec::new();
    loop {
        let rows = desk.databases.run(&desk.project, NAME, many, read.len() as u64).await.unwrap();
        read.extend(texts(&rows).into_iter().map(|row| row[0].unwrap().parse::<usize>().unwrap()));
        if !rows.has_more {
            break;
        }
    }
    assert_eq!(read, (1..=450).collect::<Vec<_>>());
    let long = desk
        .run("select 'é' || replace('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'a', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')")
        .await;
    assert_eq!(texts(&long.unwrap())[0][0].unwrap().len(), 1026);
}

async fn who_only_looks_changes_nothing(desk: &Desk) {
    assert_eq!(texts(&desk.look("select count(*) from users").await.unwrap()), [[Some("2")]]);
    for sql in ["delete from users", "with gone as (delete from users returning 1) select * from gone", "vacuum"] {
        assert!(desk.look(sql).await.is_err(), "{sql}");
    }
    if desk.project.root.join(".env").exists() {
        for sql in ["select nextval('own')", "select set_config('transaction_read_only', 'off', false)"] {
            assert!(desk.look(sql).await.is_err(), "{sql}");
        }
        // It looks on after what failed, and in the user's session everything is as it was.
        assert!(desk.look("explain analyze delete from orders").await.is_err());
        desk.run("create temporary sequence own").await.unwrap();
        desk.run("select nextval('own')").await.unwrap();
    }
    assert_eq!(texts(&desk.look("select count(*) from users").await.unwrap()), [[Some("2")]]);
}

async fn changes_are_made_together_or_not_at_all(desk: &Desk) {
    let apply = |statements: &[&str]| {
        let statements: Vec<String> = statements.iter().map(|it| (*it).to_owned()).collect();
        let (databases, project) = (desk.databases.clone(), desk.project.clone());
        async move { databases.apply(&project, NAME, &statements).await }
    };
    let name =
        async || texts(&desk.run("select name from users where id = 1").await.unwrap())[0][0].unwrap().to_owned();
    let change = "UPDATE users SET name = 'Eva' WHERE id = 1";
    assert!(apply(&[change, "UPDATE users SET name = 'x' WHERE id = 9"]).await.is_err());
    assert!(apply(&[change, "INSERT INTO users (id) VALUES (3)"]).await.is_err());
    assert_eq!(name().await, "Ana");
    apply(&[change, "INSERT INTO users (id, name) VALUES (3, 'Cy')", "DELETE FROM orders WHERE id = 1"]).await.unwrap();
    assert_eq!(name().await, "Eva");
    // What the user began is theirs to commit, or not.
    desk.run("begin").await.unwrap();
    desk.run("update users set name = 'Fay' where id = 1").await.unwrap();
    assert!(apply(&["UPDATE users SET name = 'x' WHERE id = 9"]).await.is_err());
    apply(&["UPDATE users SET note = 'y' WHERE id = 1"]).await.unwrap();
    assert_eq!(name().await, "Fay");
    desk.run("rollback").await.unwrap();
    let rows = desk.run("select name, note from users where id = 1").await.unwrap();
    assert_eq!(texts(&rows), [[Some("Eva"), None]]);
}

#[tokio::test]
async fn a_long_statement_can_be_stopped() {
    for desk in desks() {
        let desk = Arc::new(desk);
        let forever =
            "with recursive n(i) as (select 1 union all select i + 1 from n where i > 0) select max(i % 7) from n";
        let running = tokio::spawn({
            let desk = desk.clone();
            async move { desk.run(forever).await }
        });
        while lock(&desk.databases.link(&desk.project, NAME).await.unwrap().stop).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        desk.databases.stop(&desk.project, NAME).await.unwrap();
        assert!(running.await.unwrap().is_err());
        assert_eq!(texts(&desk.run("select 1").await.unwrap()), [[Some("1")]]);
    }
}

#[tokio::test]
async fn what_the_user_adds_is_kept_without_its_password() {
    let desk = Desk::new(None);
    std::fs::write(desk.project.root.join(".env"), "DATABASE_URL=postgres://app:in-env@db.example.com/shop\n").unwrap();
    let other = desk.project.root.join("other.db");
    rusqlite::Connection::open(&other).unwrap().execute_batch("CREATE TABLE t (n)").unwrap();
    let names =
        async || desk.databases.list(&desk.project).await.unwrap().into_iter().map(|it| it.name).collect::<Vec<_>>();
    assert_eq!(names().await, ["shop", "app.db", "other.db"]);
    let name = desk.databases.add(&desk.project, "postgres://me@localhost/mine").await.unwrap();
    assert!(desk.databases.add(&desk.project, "mysql://me@localhost/mine").await.is_err());
    desk.databases.open_to_agents(&desk.project, "shop", true).await.unwrap();
    assert_eq!((name.as_str(), names().await[0].as_str()), ("mine", "mine"));
    let shown = serde_json::to_string(&desk.databases.list(&desk.project).await.unwrap()).unwrap();
    assert!(!shown.contains("in-env") && shown.contains("\"is_open_to_agents\":true"), "{shown}");
    desk.databases.forget(&desk.project, "mine").await.unwrap();
    assert_eq!(names().await.len(), 3);
    // A table without a key has the number of its rows.
    let rows =
        desk.databases.run(&desk.project, Some("other.db"), "insert into t values (x'00ff'), (1.0)", 0).await.unwrap();
    assert_eq!(rows.count, Some(2));
    let rows = desk.databases.run(&desk.project, Some("other.db"), "select rowid, * from t", 0).await.unwrap();
    assert_eq!(texts(&rows), [[Some("1"), Some("x'00ff'")], [Some("2"), Some("1.0")]]);
    assert_eq!(rows.source.unwrap().columns, [Some("rowid".into()), Some("n".into())]);
}
