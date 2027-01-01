#pragma once
#include "rust/cxx.h"
#include <libtorrent/session.hpp>
#include <libtorrent/torrent_handle.hpp>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <unordered_map>
#include <unordered_set>

namespace rbittorrent {
// Defined by the code cxx generates from mod.rs.
struct Details;
struct ParsedTorrent;
struct SessionOptions;
struct TorrentStatus;
struct Updates;

/// A libtorrent session in which the app's own ids name the torrents.
class Session {
public:
    explicit Session(SessionOptions const& options);

    void add(std::int64_t id, rust::Slice<const std::uint8_t> resume_data);
    void pause(std::int64_t id);
    void resume(std::int64_t id);
    bool remove(std::int64_t id, bool delete_files);

    void set_file_priority(std::int64_t id, rust::Slice<const std::int32_t> files, std::uint8_t priority);
    rust::Vec<Details> details(rust::Slice<const std::int64_t> ids) const;

    void request_statuses();
    void request_changed_resume_data();
    std::size_t pending_requests() const;
    void suspend();
    Updates take_updates();

private:
    void request_resume_data(lt::torrent_handle const& torrent, lt::resume_data_flags_t flags);
    bool is_news(lt::alert const* alert, std::int64_t id);
    bool has_new_priorities(std::int64_t id, lt::torrent_handle const& torrent) const;

    // Both hold the same torrents. Alerts name a handle, and the app names an id.
    std::unordered_map<std::int64_t, lt::torrent_handle> torrents_;
    std::unordered_map<lt::torrent_handle, std::int64_t> ids_;
    // Saves and file deletions that libtorrent has not answered yet.
    std::size_t pending_requests_ = 0;
    // Priorities that the disk thread still has to apply, by torrent and then by file.
    std::unordered_map<std::int64_t, std::unordered_map<std::int32_t, lt::download_priority_t>> new_priorities_;
    // Torrents whose files were checked since they were added.
    std::unordered_set<std::int64_t> checked_;
    // Torrents that stopped by themselves and weren't resumed since.
    std::unordered_set<std::int64_t> stopped_;
    // Last, so that it closes before the maps go away.
    lt::session session_;
};

rust::String libtorrent_version();
ParsedTorrent parse_torrent_file(rust::Slice<const std::uint8_t> file, rust::Str folder,
                                 rust::Slice<const std::uint8_t> priorities);
ParsedTorrent parse_magnet_link(rust::Str link, rust::Str folder);
std::unique_ptr<Session> new_session(SessionOptions const& options);
}
