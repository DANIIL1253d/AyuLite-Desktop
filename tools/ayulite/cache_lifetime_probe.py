"""Run the actual cache cleanup method bodies without building the GUI."""

from pathlib import Path
import shutil
import subprocess


ROOT = Path(__file__).resolve().parents[2]


def method(path, signature):
    source = (ROOT / path).read_text(encoding="utf-8-sig")
    start = source.index(signature)
    opening = source.index("{", start)
    depth = 1
    end = opening + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


fixture = r'''
#include <algorithm>
#include <functional>
#include <iostream>
#include <map>
#include <mutex>
#include <unordered_map>
#include <vector>

template <typename T> using not_null = T;
struct Id { long long value = 1; operator long long() const { return value; } };
struct MessageId { long long bare = 1; operator long long() const { return bare; } };
struct Peer { Id id; };
struct HistoryItem;
namespace Data {
struct Group { std::vector<HistoryItem*> items; };
struct GroupManager {
    Group group;
    const Group *find(HistoryItem *item) const;
    void unregisterMessage(HistoryItem *item) { std::erase(group.items, item); }
};
struct MessageUpdate { enum class Flag { Destroyed }; };
struct EventStream {
    std::function<void(HistoryItem*)> callback;
    void fire_copy(HistoryItem *item) { if (callback) callback(item); }
};
struct Restricted { void remove(HistoryItem*) {} };
struct Session {
    EventStream _itemRemoved;
    Restricted _possiblyRestricted;
    std::map<int, HistoryItem*> _highlightings;
    std::map<long long, int> _nonChannelMessages;
    std::map<long long, int> messages;
    GroupManager groupManager;
    std::function<void(HistoryItem*)> onMessageUpdated;
    Session &session() { return *this; }
    Session &changes() { return *this; }
    void messageUpdated(HistoryItem *item, MessageUpdate::Flag) {
        if (onMessageUpdated) onMessageUpdated(item);
    }
    GroupManager &groups() { return groupManager; }
    void removeDependencyMessage(HistoryItem*) {}
    auto *messagesListForInsert(Id) { return &messages; }
    void unregisterMessage(not_null<HistoryItem*> item);
};
}
struct History {
    Peer *peer;
    Data::Session *session;
    Data::Session &owner() { return *session; }
};
struct HistoryItem {
    History *context;
    MessageId id;
    bool grouped = false;
    History *history() { return context; }
    bool hasPossibleRestrictions() const { return false; }
};
const Data::Group *Data::GroupManager::find(HistoryItem *item) const {
    return item->grouped && group.items.size() > 1 ? &group : nullptr;
}
bool peerIsChannel(Id) { return true; }
bool IsServerMsgId(MessageId) { return true; }
struct AyuSettings {
    bool enabled = false;
    bool filtersEnabled() const { return enabled; }
    static AyuSettings &getInstance() { static AyuSettings value; return value; }
};
namespace FiltersCacheController {
std::mutex filteredMessagesMutex;
std::unordered_map<long long, std::unordered_map<long long, bool>> filteredMessages;
void invalidate(not_null<HistoryItem*> item);
}
namespace FiltersController { void invalidate(not_null<HistoryItem*> item); }
'''

cache_source = "Telegram/SourceFiles/ayu/features/filters/filters_cache_controller.cpp"
controller_source = "Telegram/SourceFiles/ayu/features/filters/filters_controller.cpp"
fixture += "\nnamespace FiltersCacheController {\n"
fixture += method(cache_source, "void invalidateSingle(") + "\n"
fixture += method(cache_source, "void invalidate(") + "\n}\n"
fixture += "namespace FiltersController {\n"
fixture += method(controller_source, "void invalidate(") + "\n}\n"
fixture += "namespace Data {\n"
fixture += method("Telegram/SourceFiles/data/data_session.cpp", "void Session::unregisterMessage(")
fixture += "\n}\n"
fixture += r'''
int main() {
    using FiltersCacheController::filteredMessages;
    auto failures = 0;
    const auto check = [&](bool passed, const char *name) {
        std::cout << (passed ? "PASS " : "FAIL ") << name << '\n';
        failures += !passed;
    };
    Data::Session session;
    Peer peer;
    History history{ &peer, &session };
    HistoryItem first{ &history, { 10 } };
    HistoryItem second{ &history, { 20 } };

    filteredMessages[1] = {{10, true}};
    FiltersCacheController::invalidateSingle(&first);
    check(filteredMessages.empty(), "last entry releases the dialog cache");

    filteredMessages[1] = {{10, true}, {20, false}};
    FiltersCacheController::invalidateSingle(&first);
    check(filteredMessages.at(1).size() == 1 && !filteredMessages.at(1).at(20),
        "invalidating one message preserves its sibling");

    filteredMessages.clear();
    filteredMessages[1] = {{10, true}};
    AyuSettings::getInstance().enabled = false;
    FiltersController::invalidate(&first);
    check(filteredMessages.empty(), "disabled filters still release cached messages");

    filteredMessages.clear();
    filteredMessages[1] = {{10, true}, {20, false}};
    session.unregisterMessage(&first);
    check(filteredMessages.contains(1) && filteredMessages.at(1).size() == 1
        && filteredMessages.at(1).contains(20),
        "message removal releases only the obsolete cache entry");

    filteredMessages.clear();
    session.groupManager.group.items = { &first, &second };
    first.grouped = second.grouped = true;
    filteredMessages[1] = {{10, true}, {20, true}};
    FiltersCacheController::invalidate(&first);
    check(filteredMessages.empty(), "album invalidation releases the whole album cache");

    const auto removesRecachedAlbum = [&](bool changesStream) {
        session.groupManager.group.items = { &first, &second };
        filteredMessages[1] = {{10, true}, {20, true}};
        const auto recache = [&](HistoryItem *removed) {
            if (const auto group = session.groups().find(removed)) {
                for (const auto member : group->items) {
                    filteredMessages[1][member->id.bare] = true;
                }
            }
        };
        if (changesStream) {
            session.onMessageUpdated = recache;
        } else {
            session._itemRemoved.callback = recache;
        }
        session.unregisterMessage(&first);
        session.onMessageUpdated = nullptr;
        session._itemRemoved.callback = nullptr;
        return filteredMessages.empty() && session.groups().group.items.size() == 1;
    };
    check(removesRecachedAlbum(false), "itemRemoved callbacks cannot retain the old album cache");
    check(removesRecachedAlbum(true), "messageUpdated callbacks cannot retain the old album cache");

    filteredMessages.clear();
    first.grouped = second.grouped = false;
    for (auto i = 0; i != 10000; ++i) {
        peer.id.value = i;
        filteredMessages[i][10] = false;
        session.unregisterMessage(&first);
    }
    check(filteredMessages.empty(), "visiting 10000 dialogs leaves no obsolete cache entries");
    return failures ? 1 : 0;
}
'''


if __name__ == "__main__":
    compiler = shutil.which("cl")
    if not compiler:
        raise SystemExit("Run from an x64 Visual Studio developer prompt (cl.exe required).")
    output = ROOT / "out" / "ayulite-cache-probe"
    output.mkdir(parents=True, exist_ok=True)
    source = output / "cache_lifetime_probe.cpp"
    source.write_text(fixture, encoding="utf-8")
    executable = output / "cache_lifetime_probe.exe"
    subprocess.run(
        [compiler, "/nologo", "/std:c++20", "/EHsc", "/W4", str(source),
         f"/Fe:{executable}", f"/Fo:{output / 'cache_lifetime_probe.obj'}"],
        check=True,
    )
    subprocess.run([str(executable)], check=True)
