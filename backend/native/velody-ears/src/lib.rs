//! Programs that listen with a trained model. The models run in the same native libraries as before, loaded when a program
//! starts; what is around them is reckoned here.

pub mod ct2;
pub mod fft;
pub mod helper;
pub mod listener;
pub mod mel;
pub mod native;
pub mod recognizer;
pub mod resample;
pub mod service;
pub mod tokens;
pub mod wav;
