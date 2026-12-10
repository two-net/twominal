//! fish. It has the smart command line's features itself, so the smart command line stays out of
//! its way (SCL-08); Twominal never launches it on its own or depends on it (C-02).

use super::Known;

pub const FISH: Known = Known::OwnFeatures("fish");
