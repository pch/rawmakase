//! Desktop text only. English messages are stable lookup keys; translating a
//! label never changes a command, a saved panel name or a user's own text.
use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) enum Language {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
}

impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "en" => Ok(Self::English),
            "zh-CN" => Ok(Self::SimplifiedChinese),
            _ => Err(serde::de::Error::custom("unsupported interface language")),
        }
    }
}

impl Language {
    pub(in crate::app) const ALL: [Self; 2] = [Self::English, Self::SimplifiedChinese];

    pub(in crate::app) fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::SimplifiedChinese => "简体中文",
        }
    }

    pub(in crate::app) fn text(self, english: &str) -> &str {
        match self {
            Self::English => english,
            Self::SimplifiedChinese => catalogue::ZH_CN
                .binary_search_by_key(&english, |(key, _)| key)
                .map_or(english, |index| catalogue::ZH_CN[index].1),
        }
    }

    pub(in crate::app) fn plural(self, n: usize, one: &str, many: &str) -> String {
        format!("{n} {}", self.text(if n == 1 { one } else { many }))
    }

    /// Disambiguates short messages whose meaning depends on the control.
    pub(in crate::app) fn contextual<'a>(self, key: &str, english: &'a str) -> &'a str {
        match self {
            Self::English => english,
            Self::SimplifiedChinese => catalogue::ZH_CN
                .binary_search_by_key(&key, |(key, _)| key)
                .map_or(english, |index| catalogue::ZH_CN[index].1),
        }
    }

    /// Substitutes already-formatted values once, so braces in a file name or an
    /// error cannot become another placeholder. Both languages use the same keys.
    pub(in crate::app) fn format(self, english: &str, values: &[(&str, String)]) -> String {
        let template = self.text(english);
        let mut output = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(start) = rest.find('{') {
            output.push_str(&rest[..start]);
            let Some(end) = rest[start..].find('}') else {
                output.push_str(&rest[start..]);
                return output;
            };
            let end = start + end + 1;
            let key = &rest[start..end];
            match values.iter().find(|(name, _)| *name == key) {
                Some((_, value)) => output.push_str(value),
                None => output.push_str(key),
            }
            rest = &rest[end..];
        }
        output.push_str(rest);
        output
    }
}

pub(in crate::app) fn language(ctx: &egui::Context) -> Language {
    ctx.data(|data| data.get_temp(egui::Id::new("interface-language")))
        .unwrap_or_default()
}

pub(in crate::app) fn set_language(ctx: &egui::Context, language: Language) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("interface-language"), language));
    ctx.request_repaint();
}

pub(in crate::app) fn tr<'a>(ctx: &egui::Context, english: &'a str) -> &'a str {
    language(ctx).text(english)
}

mod catalogue;

#[cfg(test)]
mod tests;
