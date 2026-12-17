use serde::Deserialize;
use serde_json::{Value, json};
use std::{cmp::Reverse, collections::HashSet, num::NonZeroUsize};

pub(crate) const SEARCH: &str = "search_user_guide";
pub(crate) const READ: &str = "read_user_guide";
const SOURCES: &[(&str, &str, &str)] = include!(concat!(env!("OUT_DIR"), "/user_guides.rs"));
const INVALID_ARGUMENTS: &str = "native.ai.tool.failed";

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Language {
    #[default]
    En,
    De,
}

impl Language {
    fn code(&self) -> &'static str {
        match self {
            Self::En => "en",
            Self::De => "de",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    limit: Option<NonZeroUsize>,
    #[serde(default)]
    language: Language,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    id: String,
    #[serde(default)]
    language: Language,
}

struct Article {
    id: &'static str,
    language: &'static str,
    source: &'static str,
    title: &'static str,
    summary: &'static str,
}

impl Article {
    fn reference(&self) -> Value {
        json!({
            "id": self.id,
            "language": self.language,
            "title": self.title,
            "summary": self.summary,
            "url": format!("situate://guide/{}", self.id),
        })
    }

    fn relevance(&self, terms: &HashSet<&str>) -> (usize, usize) {
        let title = self.title.to_lowercase();
        let summary = self.summary.to_lowercase();
        let source = self.source.to_lowercase();
        let mut matched = 0;
        let mut weight = 0;
        for term in terms {
            let score = if title.contains(term) || self.id.contains(term) {
                3
            } else if summary.contains(term) {
                2
            } else if source.contains(term) {
                1
            } else {
                continue;
            };
            matched += 1;
            weight += score;
        }
        (matched, weight)
    }
}

fn articles() -> impl Iterator<Item = Article> {
    SOURCES.iter().map(|&(id, language, source)| {
        let mut lines = source.lines();
        let title = lines
            .next()
            .and_then(|line| line.strip_prefix("= "))
            .expect("User guide title");
        let summary = lines
            .take_while(|line| !line.is_empty())
            .find_map(|line| line.strip_prefix(":description: "))
            .expect("User guide description");
        Article {
            id,
            language,
            source,
            title,
            summary,
        }
    })
}

fn search(input: Search) -> Result<Value, &'static str> {
    if input.query.chars().count() > 256 {
        return Err(INVALID_ARGUMENTS);
    }
    let query = input.query.to_lowercase();
    let terms = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|term| !term.is_empty())
        .collect::<HashSet<_>>();
    if terms.is_empty() {
        return Err(INVALID_ARGUMENTS);
    }
    let language = input.language.code();
    let mut ranked = articles()
        .filter_map(|article| {
            let (matched, weight) = article.relevance(&terms);
            (matched > 0).then_some((
                Reverse((matched, weight, article.language == language)),
                article,
            ))
        })
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(score, article)| (*score, article.id));
    let limit = input.limit.map_or(ranked.len(), NonZeroUsize::get);
    let mut seen = HashSet::new();
    let results = ranked
        .into_iter()
        .filter(|(_, article)| seen.insert(article.id))
        .take(limit)
        .map(|(_, article)| article.reference())
        .collect::<Vec<_>>();
    Ok(json!({"results": results}))
}

pub(crate) fn execute(name: &str, arguments: Value) -> Result<Value, &'static str> {
    match name {
        SEARCH => search(serde_json::from_value(arguments).map_err(|_| INVALID_ARGUMENTS)?),
        READ => {
            let input: Read = serde_json::from_value(arguments).map_err(|_| INVALID_ARGUMENTS)?;
            let article = articles()
                .filter(|article| article.id == input.id)
                .max_by_key(|article| article.language == input.language.code())
                .map(|article| {
                    let mut reference = article.reference();
                    reference["content"] = json!(article.source);
                    reference
                });
            Ok(json!({"article": article}))
        }
        _ => Err("native.ai.tool.unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_ranks_matches_and_finds_translated_guides() {
        let results = execute(SEARCH, json!({"query": "IMAP email"})).unwrap();
        assert_eq!(
            results["results"][0]["id"],
            "connect-an-email-account-with-imap"
        );
        assert!(results["results"][0].get("content").is_none());
        for (query, expected) in [
            ("Abrechnungsproblem", "when-the-ai-provider-cannot-reply"),
            ("Arbeitsbereich erstellen", "create-a-workspace"),
            ("E-Mail versenden", "send-email-from-situate"),
            ("Kalender verbinden", "connect-your-calendar"),
        ] {
            let results = execute(SEARCH, json!({"query": query, "language": "de"})).unwrap();
            assert_eq!(results["results"][0]["id"], expected, "{query}");
            assert_eq!(results["results"][0]["language"], "de");
        }
    }

    #[test]
    fn search_limit_selects_the_top_matches_and_is_optional() {
        let all = execute(SEARCH, json!({"query":"Situate"})).unwrap();
        let all = all["results"].as_array().unwrap();
        assert!(all.len() > 8);
        for limit in [1, 8] {
            let limited = execute(SEARCH, json!({"query":"Situate", "limit":limit})).unwrap();
            assert_eq!(limited["results"].as_array().unwrap(), &all[..limit]);
        }
        assert!(execute(SEARCH, json!({"query":"Situate", "limit":0})).is_err());
    }

    #[test]
    fn reads_complete_article_in_default_and_requested_language_with_the_same_link() {
        let result = execute(READ, json!({"id":"build-a-plugin"})).unwrap();
        assert_eq!(result["article"]["language"], "en");
        assert_eq!(result["article"]["url"], "situate://guide/build-a-plugin");
        assert_eq!(
            result["article"]["content"],
            include_str!("../../src/user-guide/content/articles/build-a-plugin.adoc")
        );
        let translated = execute(READ, json!({"id":"build-a-plugin", "language":"de"})).unwrap();
        assert_eq!(translated["article"]["language"], "de");
        assert_eq!(translated["article"]["url"], result["article"]["url"]);
        assert_eq!(
            translated["article"]["content"],
            include_str!("../../src/user-guide/content/de/build-a-plugin.adoc")
        );
    }

    #[test]
    fn unknown_guides_and_queries_return_no_match() {
        assert_eq!(
            execute(SEARCH, json!({"query":"trebuchet"})).unwrap(),
            json!({"results":[]})
        );
        assert_eq!(
            execute(READ, json!({"id":"../catalog.json"})).unwrap(),
            json!({"article":null})
        );
        assert!(execute(SEARCH, json!({"query":"   "})).is_err());
    }
}
