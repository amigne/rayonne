//! `check-module`: tells those who write a source module whether it follows the contract.

use std::time::Instant;

use anyhow::{bail, Result};

use super::contract::{self, Question};
use super::{Address, Problem};
use crate::apart;
use crate::error::AppError;
use crate::kind::Kind;
use crate::sources::isbn13;

/// Its key, which would be seen by others on the command line.
const KEY: &str = "RAYONNE_MODULE_KEY";

/// Runs the command if it is this one: `check-module ADDRESS [ISBN] [TITLE]`, with one of them, both or none.
pub async fn run(args: &[String]) -> Result<bool> {
    let [command, url, rest @ ..] = args else {
        return Ok(false);
    };
    if command != "check-module" {
        return Ok(false);
    }
    let (isbn, title) = match rest {
        [] => (None, None),
        [isbn] if isbn13(isbn).is_some() => (Some(isbn), None),
        [title] => (None, Some(title)),
        [isbn, title] => (Some(isbn), Some(title)),
        _ => bail!("check-module takes an address, then an ISBN and a title that it knows"),
    };
    let address =
        Address::new(url, std::env::var(KEY).ok()).map_err(|e| anyhow::anyhow!("{}", told(&e)))?;
    let faults = check(&address, isbn.map(|s| &**s), title.map(|s| &**s)).await;
    match faults {
        0 => println!(
            "\nThis module follows version {} of the contract.",
            contract::VERSION
        ),
        n => bail!("{n} to correct: see docs/source-modules.md"),
    }
    Ok(true)
}

fn told(e: &AppError) -> String {
    match e {
        AppError::Rejected(_, message) | AppError::RejectedWith(_, message, _) => message.clone(),
        e => format!("{e:?}"),
    }
}

/// Prints each check, and returns how many failed.
pub async fn check(address: &Address, isbn: Option<&str>, title: Option<&str>) -> usize {
    let mut faults = 0;
    let mut say = |what: &str, problem: Option<String>| match problem {
        None => println!("ok      {what}"),
        Some(problem) => {
            faults += 1;
            println!("WRONG   {what}: {problem}");
        }
    };
    let reason = |problem: Problem| told(&problem.into());

    let description = match address.describe().await {
        Ok(description) => description,
        Err(problem) => {
            say("GET /v1/source", Some(reason(problem)));
            return faults;
        }
    };
    say(&format!("GET /v1/source: {}", description.name), None);
    if description.fields.is_empty() {
        say("fields", Some("none that the contract knows".to_string()));
    }

    let kind = description.types.first().copied().unwrap_or(Kind::Book);
    let unknown = ("9780000000002", "A book that no catalogue knows 7f3a");
    let known = (isbn.is_some() || title.is_some()).then_some((isbn, title.unwrap_or("")));
    let questions = [(Some(unknown.0), unknown.1, false)].into_iter();
    let questions = questions.chain(known.map(|(isbn, title)| (isbn, title, true)));
    let mut covers = Vec::new();
    for (isbn, title, is_known) in questions {
        let question = Question {
            kind,
            isbn: isbn.and_then(crate::sources::isbn13),
            title,
            authors: &[],
            series: None,
            number: None,
            language: None,
        };
        let what = match is_known {
            true => "POST /v1/find, about the book given",
            false => "POST /v1/find, about a book that does not exist",
        };
        let start = Instant::now();
        let answer = address.json("find", Some(&question)).await;
        let answer = answer.and_then(|answer| {
            let is_empty = answer["results"].as_array().is_some_and(Vec::is_empty);
            Ok((contract::check(&answer)?, is_empty))
        });
        let problem = match answer {
            Err(problem) => Some(reason(problem)),
            Ok(((wrong, named), is_empty)) => {
                covers.extend(named);
                match (wrong.is_empty(), is_known && is_empty) {
                    (false, _) => Some(wrong.join(", ")),
                    (true, true) => Some("it finds nothing".to_string()),
                    (true, false) => None,
                }
            }
        };
        let time = format!("{what} ({:.1} s)", start.elapsed().as_secs_f64());
        say(&time, problem);
    }
    if let Some(id) = covers.first() {
        let problem = match address.image(id).await {
            Err(problem) => Some(reason(problem)),
            Ok(image) => match apart::cover(&image).await {
                Ok(Some(_)) => None,
                _ => Some("not an image that can be read".to_string()),
            },
        };
        say("GET /v1/covers/{id}", problem);
    }
    faults
}
