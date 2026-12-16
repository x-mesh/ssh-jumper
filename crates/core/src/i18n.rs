//! 사용자에게 보이는 문구의 언어.
//!
//! 사용자에게 닿는 메시지는 만들 때 한국어와 영어를 함께 담은 [`L10n`]으로 만들고,
//! 표시하는 순간 [`Lang`]으로 고른다. 그래서 언어를 바꾸면 이미 만들어진 오류 문구도 바뀐다.
//! 로그는 진단용이라 한국어([`L10n::ko`])로 남긴다.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    Ko,
    En,
}

impl Lang {
    /// BCP 47 언어 태그(`ko-KR`, `en`, `ja_JP` 등)를 고른다. 한국어가 아니면 영어로 본다.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        if primary == "ko" { Lang::Ko } else { Lang::En }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ko => "ko",
            Lang::En => "en",
        }
    }
}

/// 설정에 저장하는 언어 선택. `System`이면 macOS 언어를 따른다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePref {
    #[default]
    System,
    Ko,
    En,
}

impl LanguagePref {
    pub fn resolve(self, system: Lang) -> Lang {
        match self {
            LanguagePref::System => system,
            LanguagePref::Ko => Lang::Ko,
            LanguagePref::En => Lang::En,
        }
    }
}

/// 두 언어로 된 사용자용 문구. `Display`는 한국어를 쓴다(로그용).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct L10n {
    pub ko: String,
    pub en: String,
}

impl L10n {
    pub fn new(ko: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            ko: ko.into(),
            en: en.into(),
        }
    }

    /// 번역하지 않는 외부 원문(ssh 오류, OS 오류 문구 등)을 두 언어에 그대로 쓴다.
    pub fn raw(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            ko: text.clone(),
            en: text,
        }
    }

    pub fn get(&self, lang: Lang) -> &str {
        match lang {
            Lang::Ko => &self.ko,
            Lang::En => &self.en,
        }
    }

    /// `"{접두}: {원인}"`처럼 원인 문구를 언어별로 이어 붙인다.
    pub fn caused_by(prefix: L10n, cause: &L10n) -> Self {
        Self {
            ko: format!("{}: {}", prefix.ko, cause.ko),
            en: format!("{}: {}", prefix.en, cause.en),
        }
    }
}

impl fmt::Display for L10n {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.ko)
    }
}

/// 사용자에게 보일 수 있는 오류 타입이 구현한다. `Display`(한국어)는 로그에 쓴다.
pub trait Localize {
    fn localize(&self) -> L10n;
}
