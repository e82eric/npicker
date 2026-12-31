//! Copy mode over rows of text: what its keys do, where its cursor and its
//! selection are, and how it searches. Nothing here draws or knows a window;
//! `nfm-egui` shows it over a picker's previews.
pub mod copy_controller;
pub mod copy_mode;
pub mod document_search;
pub mod keys;
pub mod quick_select;
pub mod search_service;
mod view;
