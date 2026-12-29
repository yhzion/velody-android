use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde::Serialize;
use serde_json::{Map, Value};
use velody_logic::booked::{self, BookedError, Spec, When};

fn answer(result: Result<impl Serialize, BookedError>) -> Asked {
    match result {
        Ok(value) => got(value),
        Err(error) => Ok(Answer::Raises(error.py_exception())),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let value = || args.read::<Value>(0, "value", None);
    let spec = || args.read::<Spec>(0, "spec", None);
    let now = || args.read(1, "now", None);
    match name {
        "_minutes" => answer(booked::_minutes(&value()?)),
        "_clock" => answer(booked::_clock(&value()?)),
        "_date" => answer(booked::_date(&value()?)),
        "_days" => answer(booked::_days(&value()?)),
        "alike" => got(booked::alike(&args.read(0, "one", None)?, &args.read(1, "other", None)?)),
        "_day" => got(booked::_day(args.read(0, "day", None)?, args.read(1, "today", None)?)),
        "_hour" => got(booked::_hour(args.read(0, "minutes", None)?)),
        "_span" => got(booked::_span(args.read(0, "minutes", None)?)),
        "next_after" => answer(booked::next_after(&spec()?, args.number(1, "after")?)),
        "moment" => answer(booked::moment(args.number(0, "at")?, now()?)),
        "said" => answer(booked::said(&spec()?, now()?)),
        "read" => answer(booked::read(&args.read::<When>(0, "raw", None)?, now()?)),
        "moved" => answer(booked::moved(
            &spec()?,
            &args.read::<Map<String, Value>>(1, "old", None)?,
            &args.read(2, "new", None)?,
            args.read(3, "now", None)?,
        )),
        _ => Err(NotAsked(format!("unknown booked function: {name}"))),
    }
}
