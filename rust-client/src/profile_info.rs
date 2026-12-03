use crate::archive::Result;
use grammers_client::{Client, peer::Peer, tl};
use grammers_session::types::{PeerKind, PeerRef};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SharedKind {
    Photos,
    Videos,
    Files,
    Music,
    Voice,
    Gifs,
    Links,
}

impl SharedKind {
    pub const ALL: [Self; 7] = [
        Self::Photos,
        Self::Videos,
        Self::Files,
        Self::Music,
        Self::Voice,
        Self::Gifs,
        Self::Links,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Photos => "Фотографии",
            Self::Videos => "Видео",
            Self::Files => "Файлы",
            Self::Music => "Аудиофайлы",
            Self::Voice => "Голосовые сообщения",
            Self::Gifs => "GIF",
            Self::Links => "Ссылки",
        }
    }
    pub fn filter(self) -> tl::enums::MessagesFilter {
        use tl::enums::MessagesFilter as F;
        match self {
            Self::Photos => F::InputMessagesFilterPhotos,
            Self::Videos => F::InputMessagesFilterVideo,
            Self::Files => F::InputMessagesFilterDocument,
            Self::Music => F::InputMessagesFilterMusic,
            Self::Voice => F::InputMessagesFilterVoice,
            Self::Gifs => F::InputMessagesFilterGif,
            Self::Links => F::InputMessagesFilterUrl,
        }
    }
    fn from_filter(filter: &tl::enums::MessagesFilter) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.filter() == *filter)
    }
}

#[derive(Clone, Default)]
pub struct Info {
    pub phone: Option<String>,
    pub username: Option<String>,
    pub about: String,
    pub birthday: Option<String>,
    pub personal_channel: Option<String>,
    pub common_count: u32,
    pub common_groups: Vec<String>,
    pub common_error: Option<String>,
    pub gifts: Option<u32>,
    pub members: Option<u32>,
    pub counters: Vec<(SharedKind, u32)>,
    pub counters_inexact: bool,
    pub counter_error: Option<String>,
}

fn birthday(value: tl::enums::Birthday) -> Option<String> {
    let tl::enums::Birthday::Birthday(b) = value;
    const MONTHS: [&str; 12] = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    let month = MONTHS.get(usize::try_from(b.month.checked_sub(1)?).ok()?)?;
    if !(1..=31).contains(&b.day) {
        return None;
    }
    Some(format!(
        "{} {}{}",
        b.day,
        month,
        b.year.map_or(String::new(), |y| format!(" {y}"))
    ))
}

pub async fn fetch(client: &Client, peer: PeerRef) -> Result<Info> {
    let mut info = Info::default();
    match peer.id.kind() {
        PeerKind::User => {
            let tl::enums::users::UserFull::Full(data) = client
                .invoke(&tl::functions::users::GetFullUser { id: peer.into() })
                .await?;
            let tl::enums::UserFull::Full(full) = data.full_user;
            if let Some(user) = data
                .users
                .into_iter()
                .find(|u| Some(u.id()) == peer.id.bare_id())
            {
                let user = grammers_client::peer::User::from_raw(client, user);
                info.phone = user
                    .phone()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("+{}", s.trim_start_matches('+')));
                info.username = user.username().map(|s| format!("@{s}"));
            }
            info.about = full.about.unwrap_or_default();
            info.birthday = full.birthday.and_then(birthday);
            info.common_count = full.common_chats_count.max(0) as u32;
            info.gifts = full.stargifts_count.map(|n| n.max(0) as u32);
            if let Some(id) = full.personal_channel_id {
                info.personal_channel = data.chats.iter().find_map(|raw| {
                    let p = Peer::from_raw(client, raw.clone());
                    (p.id().kind() == PeerKind::Channel && p.id().bare_id() == Some(id))
                        .then(|| p.name().unwrap_or("Канал").to_owned())
                });
            }
            if info.common_count > 0 {
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    client.invoke(&tl::functions::messages::GetCommonChats {
                        user_id: peer.into(),
                        max_id: 0,
                        limit: 50,
                    }),
                )
                .await;
                if let Ok(Ok(chats)) = result {
                    let chats = match chats {
                        tl::enums::messages::Chats::Chats(c) => c.chats,
                        tl::enums::messages::Chats::Slice(c) => c.chats,
                    };
                    info.common_groups = chats
                        .into_iter()
                        .map(|raw| {
                            Peer::from_raw(client, raw)
                                .name()
                                .unwrap_or("Группа")
                                .chars()
                                .take(128)
                                .collect()
                        })
                        .collect();
                } else {
                    info.common_error =
                        Some("Не удалось загрузить список общих групп. Обнови профиль".into());
                }
            }
        }
        PeerKind::Chat | PeerKind::Channel => {
            let data = if peer.id.kind() == PeerKind::Channel {
                client
                    .invoke(&tl::functions::channels::GetFullChannel {
                        channel: peer.into(),
                    })
                    .await?
            } else {
                client
                    .invoke(&tl::functions::messages::GetFullChat {
                        chat_id: peer.id.bare_id().ok_or("Некорректная группа")?,
                    })
                    .await?
            };
            let tl::enums::messages::ChatFull::Full(data) = data;
            match data.full_chat {
                tl::enums::ChatFull::Full(full) => info.about = full.about,
                tl::enums::ChatFull::ChannelFull(full) => {
                    info.about = full.about;
                    info.members = full.participants_count.map(|n| n.max(0) as u32);
                    info.gifts = full.stargifts_count.map(|n| n.max(0) as u32);
                }
                tl::enums::ChatFull::CommunityFull(full) => info.about = full.about,
            }
            if let Some(channel) = data
                .chats
                .into_iter()
                .map(|raw| Peer::from_raw(client, raw))
                .find(|p| p.id() == peer.id)
                && let Peer::Channel(c) = channel
            {
                info.username = c.username().map(|u| format!("@{u}"));
            }
        }
    }
    info.about = info.about.chars().take(4096).collect();
    let counters = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.invoke(&tl::functions::messages::GetSearchCounters {
            peer: peer.into(),
            saved_peer_id: None,
            top_msg_id: None,
            filters: SharedKind::ALL
                .into_iter()
                .map(SharedKind::filter)
                .collect(),
        }),
    )
    .await;
    match counters {
        Ok(Ok(counters)) => {
            for counter in counters {
                let tl::enums::messages::SearchCounter::Counter(counter) = counter;
                if let Some(kind) = SharedKind::from_filter(&counter.filter) {
                    info.counters_inexact |= counter.inexact;
                    info.counters.push((kind, counter.count.max(0) as u32));
                }
            }
        }
        _ => {
            info.counter_error =
                Some("Не удалось загрузить количество медиа. Обнови профиль".into())
        }
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn birthdays_keep_hidden_years_hidden_and_media_filters_roundtrip() {
        assert_eq!(
            birthday(
                tl::types::Birthday {
                    day: 3,
                    month: 12,
                    year: None
                }
                .into()
            )
            .as_deref(),
            Some("3 декабря")
        );
        assert!(
            birthday(
                tl::types::Birthday {
                    day: 1,
                    month: 0,
                    year: Some(2000)
                }
                .into()
            )
            .is_none()
        );
        for kind in SharedKind::ALL {
            assert_eq!(SharedKind::from_filter(&kind.filter()), Some(kind));
        }
    }
}
