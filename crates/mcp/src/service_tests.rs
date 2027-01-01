//! Exercise the real SDK dispatch over JSON-RPC, with slow commands.
use super::*;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf};
use tokio::sync::{Semaphore, mpsc};

const LIMIT: usize = 8;
const WAIT: Duration = Duration::from_secs(5);

struct Finished(mpsc::UnboundedSender<()>);
impl Drop for Finished {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

struct Client {
    input: WriteHalf<DuplexStream>,
    output: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    started: mpsc::UnboundedReceiver<()>,
    finished: mpsc::UnboundedReceiver<()>,
    completed: mpsc::UnboundedReceiver<()>,
    gate: Arc<Semaphore>,
    task: tokio::task::JoinHandle<()>,
}

impl Client {
    async fn new() -> Self {
        let (client, transport) = tokio::io::duplex(128 * 1024);
        let (read, input) = tokio::io::split(client);
        let (start, started) = mpsc::unbounded_channel();
        let (finish, finished) = mpsc::unbounded_channel();
        let (complete, completed) = mpsc::unbounded_channel();
        let gate = Arc::new(Semaphore::new(0));
        let wait = gate.clone();
        let server = Server::new(
            move |_| {
                let (start, finish, wait, complete) = (
                    start.clone(),
                    finish.clone(),
                    wait.clone(),
                    complete.clone(),
                );
                async move {
                    let _finished = Finished(finish);
                    start.send(()).unwrap();
                    wait.acquire().await.unwrap().forget();
                    complete.send(()).unwrap();
                    Ok(Printed {
                        text: json!({"items": [{"outcome": "sent"}]}).to_string(),
                        status: 0,
                    })
                }
            },
            Options {
                allow_writes: true,
                trusted_only: false,
                gh_on_path: true,
            },
        );
        let task = tokio::spawn(async move {
            server
                .serve(transport)
                .await
                .unwrap()
                .waiting()
                .await
                .unwrap();
        });
        let mut c = Self {
            input,
            output: BufReader::new(read).lines(),
            started,
            finished,
            completed,
            gate,
            task,
        };
        c.send(
            json!({"jsonrpc":"2.0", "id":0, "method":"initialize", "params": {
                "protocolVersion":"2025-06-18", "capabilities":{},
                "clientInfo":{"name":"bounded-work-test", "version":"0"}
            }}),
        )
        .await;
        assert!(c.answer().await.get("result").is_some());
        c.send(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}))
            .await;
        c
    }

    async fn send(&mut self, value: Value) {
        self.input
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn call(&mut self, id: usize, send: bool) {
        let (name, arguments) = if send {
            (
                "pr_write_send",
                json!({"kind":"comment", "pr":"o/r#1", "body":"hello", "plan_id":"p1.test"}),
            )
        } else {
            ("pr_status", json!({"pr":"o/r#1"}))
        };
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":"tools/call", "params":{"name":name, "arguments":arguments}})).await;
    }

    async fn cancel(&mut self, id: usize) {
        self.send(
            json!({"jsonrpc":"2.0", "method":"notifications/cancelled", "params":{"requestId":id}}),
        )
        .await;
    }

    async fn answer(&mut self) -> Value {
        let line = tokio::time::timeout(WAIT, self.output.next_line())
            .await
            .expect("the server did not answer")
            .unwrap()
            .expect("server closed");
        serde_json::from_str(&line).unwrap()
    }

    async fn started(&mut self) {
        tokio::time::timeout(WAIT, self.started.recv())
            .await
            .unwrap()
            .unwrap();
    }

    async fn close(mut self) {
        self.input.shutdown().await.unwrap();
        drop(self.input);
        tokio::time::timeout(WAIT, self.task)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_burst_refuses_excess_work_without_queueing_it() {
    let mut c = Client::new().await;
    for id in 1..=LIMIT {
        c.call(id, false).await;
        c.started().await;
    }
    c.send(json!({"jsonrpc":"2.0", "id":900, "method":"tools/list", "params":{}}))
        .await;
    let listed = c.answer().await;
    assert_eq!(listed["id"], 900);
    assert!(
        listed["result"]["tools"].is_array(),
        "control requests stay available"
    );
    c.send(json!({"jsonrpc":"2.0", "id":901, "method":"tools/call", "params":{"name":"nope"}}))
        .await;
    let unknown = c.answer().await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}: not busy");
    for id in LIMIT + 1..=64 {
        c.call(id, false).await;
    }
    for _ in LIMIT + 1..=64 {
        let answer = c.answer().await;
        assert_eq!(
            answer["error"]["message"],
            "too many tool calls; wait for a call to finish, then retry"
        );
        assert!(answer["id"].as_u64().unwrap() > LIMIT as u64);
        assert_eq!(answer["error"]["code"], -31000);
        assert_eq!(
            answer["error"]["data"],
            json!({"retryable":true, "limit":LIMIT})
        );
    }
    assert!(c.started.try_recv().is_err(), "refused work must not run");
    c.gate.add_permits(LIMIT);
    for _ in 0..LIMIT {
        assert!(c.answer().await.get("result").is_some());
    }
    c.call(100, false).await;
    c.started().await;
    c.gate.add_permits(1);
    assert_eq!(c.answer().await["id"], 100);
    c.close().await;
}

#[tokio::test]
async fn cancelling_a_read_drops_its_runner_and_releases_its_slot() {
    let mut c = Client::new().await;
    for id in 1..=LIMIT {
        c.call(id, false).await;
        c.started().await;
    }
    c.cancel(1).await;
    tokio::time::timeout(WAIT, c.finished.recv())
        .await
        .expect("the cancelled read kept running")
        .unwrap();
    c.call(100, false).await;
    c.started().await;
    c.gate.add_permits(LIMIT);
    // The SDK can send a cancellation error; it is not a tool result.
    let mut done = 0;
    while done < LIMIT {
        let answer = c.answer().await;
        if answer["id"] == 1 {
            continue;
        }
        assert!(answer.get("result").is_some(), "{answer}");
        done += 1;
    }
    c.close().await;
}

#[tokio::test]
async fn cancelling_a_send_keeps_its_slot_until_it_finishes() {
    let mut c = Client::new().await;
    for id in 1..=LIMIT {
        c.call(id, id == 1).await;
        c.started().await;
    }
    c.cancel(1).await;
    c.call(100, false).await;
    let answer = c.answer().await;
    assert_eq!(answer["id"], 100);
    assert!(answer.get("error").is_some());
    assert!(c.finished.try_recv().is_err(), "a send must keep running");
    c.gate.add_permits(LIMIT);
    // rmcp discards the response to a cancelled request. It must not
    // stop the command or free its slot while the send can still run.
    for _ in 1..LIMIT {
        let answer = c.answer().await;
        assert_ne!(answer["id"], 1);
        assert!(answer.get("result").is_some());
    }
    for _ in 0..LIMIT {
        tokio::time::timeout(WAIT, c.finished.recv())
            .await
            .unwrap()
            .unwrap();
    }
    for _ in 0..LIMIT {
        c.completed
            .try_recv()
            .expect("every runner, including the send, must finish its work");
    }
    c.call(101, false).await;
    c.started().await;
    c.gate.add_permits(1);
    assert_eq!(c.answer().await["id"], 101);
    c.close().await;
}
