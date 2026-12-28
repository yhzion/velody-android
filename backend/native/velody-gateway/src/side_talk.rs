//! G5, who the boss is talking to while the conversation is open (`side_talk.py`). What is decided is
//! `velody_logic::side_talk`, and `Phone::side` holds it. Here: `_ask`, `sings`, `lets_in`, `reads`, `done_with`,
//! `_once_over`, `ask_ear`, `ask_singing`, and the calling rule of `design.md` section 5: fill the rules' `Phone` from
//! ours, call, read it back, inside one borrow; then perform its `orders`. The requests' course is `handover`
//! (there already). Haru speaks never here: `haru_speaks` is false and `withhold_haru` does nothing until Haru.
