//! `oee-edge`: reads run, shot, reject and fault signals from PLCs (Modbus TCP/RTU, S7, EtherNet/IP,
//! OPC UA) and sends them to Voltrus OEE Line as ingest events, over HTTP or MQTT. See README.md.

pub mod config;
pub mod machine;
pub mod outbox;
pub mod reader;
pub mod run;
pub mod sink;
