//! `S7 Explorer --smoke [file]`: the app's own headless self-test (run by `mt_store::smoke`, see there).
//!
//! Starts the built-in S7 simulator on a free loopback port, writes a word into a data block with the client and
//! reads it back, which runs COTP, S7 setup communication, read and write over TCP.

use mt_s7::{S7Config, S7Server, S7Tag, S7Value};

pub async fn selftest() -> Result<String, String> {
    let tag = S7Tag::parse_address("DB1.DBW0").map_err(|e| format!("address: {e}"))?;
    let server = S7Server::start(0, vec![(tag.clone(), S7Value::Word(0))]).await.map_err(|e| format!("simulator start: {e}"))?;
    let port = server.port();
    let config = S7Config { id: "smoke".into(), host: "127.0.0.1".into(), port, rack: 0, slot: 0, poll_interval_ms: 1000 };
    let result = async {
        mt_s7::write_tag(&config, &tag, S7Value::Word(0x1234)).await.map_err(|e| format!("write: {e}"))?;
        let values = mt_s7::read_tags(&config, std::slice::from_ref(&tag)).await.map_err(|e| format!("read: {e}"))?;
        match values.first() {
            Some(S7Value::Word(0x1234)) => Ok(format!("simulator on 127.0.0.1:{port}, client wrote and read back DB1.DBW0 = 0x1234")),
            other => Err(format!("read back {other:?}, expected Word(0x1234)")),
        }
    }
    .await;
    server.stop().await;
    result
}
