use std::{collections::HashMap, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
enum Category {
    #[serde(rename = "SOURCE_CATEGORY_SEARCH")]
    Search,
    #[serde(rename = "SOURCE_CATEGORY_SOCIAL")]
    Social,
    #[serde(rename = "SOURCE_CATEGORY_SHOPPING")]
    Shopping,
    #[serde(rename = "SOURCE_CATEGORY_VIDEO")]
    Video,
}

impl Category {
    fn channel(self) -> &'static str {
        match self {
            Self::Search => "Organic search",
            Self::Social => "Organic social",
            Self::Shopping => "Organic shopping",
            Self::Video => "Organic video",
        }
    }
}

#[derive(Deserialize)]
struct Row {
    source: String,
    #[serde(rename = "source category")]
    category: Category,
}

pub struct SourceCategories(HashMap<String, Category>);

impl SourceCategories {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self(HashMap::new()));
        };
        let file = std::fs::File::open(path).with_context(|| {
            format!(
                "open BUCKETSTREAM_GA4_SOURCE_CATEGORIES at {}",
                path.display()
            )
        })?;
        Self::read(file).with_context(|| {
            format!(
                "read BUCKETSTREAM_GA4_SOURCE_CATEGORIES at {}",
                path.display()
            )
        })
    }

    fn read(input: impl Read) -> Result<Self> {
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_reader(input);
        let mut categories = HashMap::new();
        for row in reader.deserialize::<Row>() {
            let row = row?;
            ensure!(
                !row.source.is_empty(),
                "empty source in GA4 source categories"
            );
            let source = row.source.to_ascii_lowercase();
            if let Some(previous) = categories.insert(source.clone(), row.category) {
                ensure!(
                    previous == row.category,
                    "conflicting GA4 categories for {source}"
                );
            }
        }
        ensure!(
            !categories.is_empty(),
            "GA4 source categories contain no entries"
        );
        Ok(Self(categories))
    }

    pub fn by_source(&self, source: &str) -> Option<&'static str> {
        self.0
            .get(&source.to_ascii_lowercase())
            .map(|category| category.channel())
    }

    pub fn by_host(&self, mut host: &str) -> Option<&'static str> {
        while let Some((_, parent)) = host.split_once('.') {
            if let Some(category) = self.0.get(host) {
                return Some(category.channel());
            }
            host = parent;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::SourceCategories;

    #[test]
    fn fallback_requires_an_explicit_csv() {
        let categories = SourceCategories::load(None).unwrap();
        assert_eq!(categories.by_host("www.ebay.com"), None);
    }

    #[test]
    fn maps_source_aliases_and_dns_suffixes_by_specificity() {
        let csv = "source,source category\r\nExample Video,SOURCE_CATEGORY_VIDEO\r\nexample.test,SOURCE_CATEGORY_SOCIAL\r\nshop.example.test,SOURCE_CATEGORY_SHOPPING\r\ntest,SOURCE_CATEGORY_SEARCH\r\n";
        let categories = SourceCategories::read(csv.as_bytes()).unwrap();
        assert_eq!(categories.by_source("EXAMPLE VIDEO"), Some("Organic video"));
        assert_eq!(
            categories.by_host("shop.example.test"),
            Some("Organic shopping")
        );
        assert_eq!(
            categories.by_host("www.example.test"),
            Some("Organic social")
        );
        assert_eq!(categories.by_host("notexample.test"), None);
        assert_eq!(categories.by_host("example.test.other"), None);
    }
}
