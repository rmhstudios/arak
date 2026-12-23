//! The Steam Store, through its public storefront JSON endpoints.
//!
//! These endpoints are unauthenticated and are what the store's own pages use.

use serde::Deserialize;

use crate::{Error, net};

const STORE: &str = "https://store.steampowered.com";

/// Store region/language settings.
#[derive(Debug, Clone)]
pub struct StoreLocale {
    /// ISO country code used for pricing, e.g. `"US"`.
    pub country: String,
    /// Steam language name, e.g. `"english"`.
    pub language: String,
}

impl Default for StoreLocale {
    fn default() -> Self {
        Self {
            country: "US".into(),
            language: "english".into(),
        }
    }
}

/// A store tile (featured, specials, top sellers, search results).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct StoreItem {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub discounted: bool,
    #[serde(default)]
    pub discount_percent: i32,
    /// Price in cents before discount.
    #[serde(default)]
    pub original_price: Option<i64>,
    /// Price in cents after discount.
    #[serde(default)]
    pub final_price: Option<i64>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub large_capsule_image: Option<String>,
    #[serde(default)]
    pub small_capsule_image: Option<String>,
    #[serde(default)]
    pub header_image: Option<String>,
    #[serde(default)]
    pub windows_available: bool,
    #[serde(default)]
    pub mac_available: bool,
    #[serde(default)]
    pub linux_available: bool,
}

/// One section of the store front page.
#[derive(Debug, Clone, Default)]
pub struct StoreSection {
    pub title: String,
    pub items: Vec<StoreItem>,
}

/// Store front page content.
#[derive(Debug, Clone, Default)]
pub struct StoreFront {
    pub featured: Vec<StoreItem>,
    pub sections: Vec<StoreSection>,
}

#[derive(Deserialize)]
struct Category {
    #[serde(default)]
    items: Vec<StoreItem>,
}

#[derive(Deserialize)]
struct Featured {
    #[serde(default)]
    large_capsules: Vec<StoreItem>,
    #[serde(default)]
    featured_win: Vec<StoreItem>,
}

/// Search result.
#[derive(Debug, Clone, Deserialize)]
pub struct SearchItem {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub tiny_image: Option<String>,
    #[serde(default)]
    pub price: Option<SearchPrice>,
    #[serde(default)]
    pub metascore: Option<String>,
    #[serde(default)]
    pub platforms: Platforms,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchPrice {
    pub currency: String,
    pub initial: i64,
    #[serde(rename = "final")]
    pub final_: i64,
}

#[derive(Debug, Clone, Copy, Deserialize, Default)]
pub struct Platforms {
    #[serde(default)]
    pub windows: bool,
    #[serde(default)]
    pub mac: bool,
    #[serde(default)]
    pub linux: bool,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    items: Vec<SearchItem>,
}

/// Full store page for an app.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct AppDetails {
    #[serde(rename = "type", default)]
    pub kind: String,
    pub name: String,
    pub steam_appid: u32,
    #[serde(default)]
    pub is_free: bool,
    #[serde(default)]
    pub short_description: String,
    #[serde(default)]
    pub about_the_game: String,
    #[serde(default)]
    pub header_image: String,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub developers: Vec<String>,
    #[serde(default)]
    pub publishers: Vec<String>,
    #[serde(default)]
    pub price_overview: Option<PriceOverview>,
    #[serde(default)]
    pub platforms: Platforms,
    #[serde(default)]
    pub metacritic: Option<Metacritic>,
    #[serde(default)]
    pub categories: Vec<Described>,
    #[serde(default)]
    pub genres: Vec<Described>,
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
    #[serde(default)]
    pub release_date: Option<ReleaseDate>,
    #[serde(default)]
    pub recommendations: Option<Recommendations>,
    #[serde(default)]
    pub achievements: Option<Achievements>,
    #[serde(default)]
    pub pc_requirements: serde_json::Value,
    #[serde(default)]
    pub dlc: Vec<u32>,
    #[serde(default)]
    pub supported_languages: String,
    #[serde(default)]
    pub website: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct PriceOverview {
    pub currency: String,
    pub initial: i64,
    #[serde(rename = "final")]
    pub final_: i64,
    pub discount_percent: i32,
    #[serde(default)]
    pub initial_formatted: String,
    #[serde(default)]
    pub final_formatted: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Metacritic {
    pub score: i32,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Described {
    pub description: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Screenshot {
    pub path_thumbnail: String,
    pub path_full: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ReleaseDate {
    #[serde(default)]
    pub coming_soon: bool,
    #[serde(default)]
    pub date: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Recommendations {
    pub total: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Achievements {
    pub total: u32,
}

#[derive(Deserialize)]
struct DetailsEnvelope {
    success: bool,
    #[serde(default)]
    data: Option<AppDetails>,
}

/// Formats a price in cents for display, e.g. `1999, "USD"` → `"$19.99"`.
pub fn format_price(cents: i64, currency: &str) -> String {
    if cents == 0 {
        return "Free".to_owned();
    }
    let major = cents / 100;
    let minor = (cents % 100).abs();
    match currency {
        "USD" | "CAD" | "AUD" | "NZD" | "MXN" | "SGD" | "HKD" => format!("${major}.{minor:02}"),
        "EUR" => format!("{major},{minor:02}€"),
        "GBP" => format!("£{major}.{minor:02}"),
        "JPY" => format!("¥ {cents}"),
        other => format!("{major}.{minor:02} {other}"),
    }
}

/// Fetches the store front page.
pub async fn front_page(locale: &StoreLocale) -> Result<StoreFront, Error> {
    let http = net::http_client()?;
    let q = [
        ("cc", locale.country.as_str()),
        ("l", locale.language.as_str()),
    ];
    let (featured, cats) = tokio::try_join!(
        async {
            Ok::<_, Error>(
                http.get(format!("{STORE}/api/featured/"))
                    .query(&q)
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<Featured>()
                    .await?,
            )
        },
        async {
            Ok::<_, Error>(
                http.get(format!("{STORE}/api/featuredcategories/"))
                    .query(&q)
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<serde_json::Value>()
                    .await?,
            )
        },
    )?;

    let mut front = StoreFront {
        featured: if featured.large_capsules.is_empty() {
            featured.featured_win
        } else {
            featured.large_capsules
        },
        sections: Vec::new(),
    };
    for (key, title) in [
        ("specials", "Special Offers"),
        ("top_sellers", "Top Sellers"),
        ("new_releases", "New & Trending"),
        ("coming_soon", "Upcoming Releases"),
    ] {
        if let Some(cat) = cats
            .get(key)
            .and_then(|v| serde_json::from_value::<Category>(v.clone()).ok())
        {
            front.sections.push(StoreSection {
                title: title.to_owned(),
                items: dedup(cat.items),
            });
        }
    }
    if front.featured.is_empty()
        && let Some(first) = front.sections.first()
    {
        front.featured = first.items.iter().take(8).cloned().collect();
    }
    Ok(front)
}

fn dedup(items: Vec<StoreItem>) -> Vec<StoreItem> {
    let mut seen = std::collections::HashSet::new();
    items.into_iter().filter(|i| seen.insert(i.id)).collect()
}

/// Searches the store by name.
pub async fn search(term: &str, locale: &StoreLocale) -> Result<Vec<SearchItem>, Error> {
    let resp: SearchResponse = net::http_client()?
        .get(format!("{STORE}/api/storesearch/"))
        .query(&[
            ("term", term),
            ("l", &locale.language),
            ("cc", &locale.country),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(resp.items)
}

/// Fetches the store page for one app.
pub async fn app_details(app_id: u32, locale: &StoreLocale) -> Result<AppDetails, Error> {
    let resp: std::collections::HashMap<String, DetailsEnvelope> = net::http_client()?
        .get(format!("{STORE}/api/appdetails"))
        .query(&[
            ("appids", app_id.to_string()),
            ("cc", locale.country.clone()),
            ("l", locale.language.clone()),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    resp.into_values()
        .next()
        .filter(|e| e.success)
        .and_then(|e| e.data)
        .ok_or_else(|| Error::Protocol(format!("store page for app {app_id} is unavailable")))
}

/// Strips HTML tags and decodes common entities from store descriptions.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let t = tag
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(t.as_str(), "br" | "p" | "h1" | "h2" | "h3" | "li" | "div")
                    && !out.ends_with('\n')
                {
                    out.push('\n');
                }
                if t == "li" && !tag.starts_with('/') {
                    out.push_str("• ");
                }
            }
            c if in_tag => tag.push(c),
            c => out.push(c),
        }
    }
    let decoded = out
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&#39;", "'")
        .replace("&reg;", "®")
        .replace("&trade;", "™");
    let mut collapsed = String::with_capacity(decoded.len());
    let mut blank = 0;
    for line in decoded.lines().map(str::trim) {
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        collapsed.push_str(line);
        collapsed.push('\n');
    }
    collapsed.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices() {
        assert_eq!(format_price(1999, "USD"), "$19.99");
        assert_eq!(format_price(0, "USD"), "Free");
        assert_eq!(format_price(505, "EUR"), "5,05€");
    }

    #[test]
    fn html() {
        let t = html_to_text(
            "<h2>About</h2><p>Fast &amp; <b>fun</b></p><ul><li>One</li><li>Two</li></ul>",
        );
        assert_eq!(t, "About\nFast & fun\n• One\n• Two");
    }
}
