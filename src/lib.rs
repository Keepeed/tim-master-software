//! TIM Master Software (TMS): agendamento de MOS por email (porte em Rust do
//! tms_tool_gui.py), emissão de PR (porte do automation-tool) e o Controle de
//! VOs com o backup de planilhas (antes o VOControl.exe, ver `vo`).

pub mod cli;
pub mod config;
pub mod contacts;
pub mod credentials;
pub mod e2e;
pub mod e2e_parse;
pub mod email;
pub mod excel;
pub mod gui;
pub mod isdp;
pub mod log;
pub mod outlook;
pub mod pipeline;
pub mod pr;
pub mod spazio;
pub mod state;
pub mod table;
pub mod vo;
