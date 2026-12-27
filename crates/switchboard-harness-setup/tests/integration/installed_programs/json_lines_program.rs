//! A program that speaks JSON-RPC, one message in each line.
use super::answered;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

pub(super) struct JsonLinesProgram {
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    /// The answer to a question of the program's.
    answer: fn(&Value) -> Value,
    calls: u64,
    _program: Child,
}

impl JsonLinesProgram {
    pub(super) fn start(mut command: Command, answer: fn(&Value) -> Value) -> Self {
        let mut program = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        Self {
            input: program.stdin.take().unwrap(),
            output: BufReader::new(program.stdout.take().unwrap()).lines(),
            answer,
            calls: 0,
            _program: program,
        }
    }

    pub(super) async fn tell(&mut self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let line = format!("{message}\n");
        self.input.write_all(line.as_bytes()).await.unwrap();
        self.input.flush().await.unwrap();
    }

    /// Reads up to the message that is waited for, and says no to each question before it.
    async fn read_until(&mut self, is_it: impl Fn(&Value) -> bool) -> Value {
        loop {
            let line = answered(self.output.next_line())
                .await
                .unwrap()
                .expect("the program goes on");
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if is_it(&message) {
                return message;
            }
            if message["method"].is_string() && !message["id"].is_null() {
                let result = (self.answer)(&message);
                self.tell(json!({"id": message["id"], "result": result}))
                    .await;
            }
        }
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Value {
        self.calls += 1;
        let id = self.calls;
        self.tell(json!({"id": id, "method": method, "params": params}))
            .await;
        let mut answer = self
            .read_until(|message| message["method"].is_null() && message["id"] == id)
            .await;
        assert!(answer["error"].is_null(), "{method}: {answer}");
        answer["result"].take()
    }

    pub(super) async fn until(&mut self, notice: &str) {
        self.read_until(|message| message["method"] == notice).await;
    }
}
