//! Resume Copilot: tailors your verified history to a job posting, with every claim on the
//! page traced to a fact you approved and checked in code before it lands.

pub mod app;
pub mod cli;
pub mod compose;
mod http;
pub mod models;
pub mod outreach;
pub mod proc;
pub mod progress;
pub mod prompt;
pub mod prompts;
pub mod render;
pub mod report;
pub mod retrieve;
pub mod reviewer;
pub mod schema;
pub mod service;
pub mod spotlight;
pub mod store;
pub mod validate;
pub mod writer;
