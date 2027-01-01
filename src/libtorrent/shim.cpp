#include "shim.h"
#include "rbittorrent/src/libtorrent/mod.rs.h"
#include <libtorrent/add_torrent_params.hpp>
#include <libtorrent/alert_types.hpp>
#include <libtorrent/announce_entry.hpp>
#include <libtorrent/load_torrent.hpp>
#include <libtorrent/magnet_uri.hpp>
#include <libtorrent/peer_info.hpp>
#include <libtorrent/read_resume_data.hpp>
#include <libtorrent/session_params.hpp>
#include <libtorrent/settings_pack.hpp>
#include <libtorrent/torrent_info.hpp>
#include <libtorrent/torrent_status.hpp>
#include <libtorrent/version.hpp>
#include <libtorrent/write_resume_data.hpp>
#include <algorithm>
#include <limits>
#include <string>
#include <utility>
#include <vector>

namespace rbittorrent {
namespace {
lt::span<char const> chars(rust::Slice<const std::uint8_t> bytes) {
    return {reinterpret_cast<char const*>(bytes.data()), static_cast<std::ptrdiff_t>(bytes.size())};
}

template <typename Bytes>
rust::Vec<std::uint8_t> to_vec(Bytes const& bytes) {
    rust::Vec<std::uint8_t> out;
    out.reserve(static_cast<std::size_t>(bytes.size()));
    for (auto const byte : bytes) out.push_back(static_cast<std::uint8_t>(byte));
    return out;
}

// Names and system messages can hold bytes that are not UTF-8, which rust::String refuses.
rust::String to_string(std::string const& text) { return rust::String::lossy(text); }

lt::session_params session_params(SessionOptions const& options) {
    lt::settings_pack settings;
    settings.set_str(lt::settings_pack::listen_interfaces, std::string(options.listen));
    settings.set_str(lt::settings_pack::dht_bootstrap_nodes, std::string(options.dht_nodes));
    settings.set_bool(lt::settings_pack::enable_dht, !options.dht_nodes.empty());
    settings.set_bool(lt::settings_pack::enable_lsd, options.use_local_network);
    settings.set_bool(lt::settings_pack::enable_upnp, options.use_local_network);
    settings.set_bool(lt::settings_pack::enable_natpmp, options.use_local_network);
    settings.set_int(lt::settings_pack::alert_mask,
                     lt::alert_category::error | lt::alert_category::status | lt::alert_category::storage);
    // libtorrent drops answers once the queue is full, and every save answers once per torrent. The
    // default only has room for 6000. This is a limit, not memory that gets reserved.
    settings.set_int(lt::settings_pack::alert_queue_size, 1'000'000);
    // Never map files into memory. For mapped files, libtorrent replaces the system's handlers for
    // invalid memory access, which the app needs to report crashes.
    settings.set_int(lt::settings_pack::mmap_file_size_cutoff, std::numeric_limits<int>::max());
    return lt::session_params(std::move(settings));
}

std::string const& name(lt::add_torrent_params const& params) {
    return params.ti ? params.ti->name() : params.name;
}

template <typename Torrent>
void set_hashes(Torrent& torrent, lt::info_hash_t const& hashes) {
    if (hashes.has_v1()) torrent.info_hash_v1 = to_vec(hashes.v1);
    if (hashes.has_v2()) torrent.info_hash_v2 = to_vec(hashes.v2);
}

template <typename Torrent>
void set_hashes(Torrent& torrent, lt::add_torrent_params const& params) {
    set_hashes(torrent, params.ti ? params.ti->info_hashes() : params.info_hashes);
}

TorrentFile to_file(lt::file_storage const& files, lt::file_index_t index) {
    auto path = files.file_path(index);
#ifdef _WIN32
    std::replace(path.begin(), path.end(), '\\', '/');
#endif
    TorrentFile out;
    out.index = static_cast<std::int32_t>(static_cast<int>(index));
    out.path = to_string(path);
    out.size = files.file_size(index);
    return out;
}

ParsedTorrent parsed(lt::add_torrent_params params, rust::Str folder) {
    params.save_path = std::string(folder);
    // Auto-managed torrents are started and stopped by libtorrent's own queue.
    params.flags &= ~(lt::torrent_flags::auto_managed | lt::torrent_flags::paused);

    ParsedTorrent torrent;
    torrent.name = to_string(name(params));
    set_hashes(torrent, params);
    torrent.resume_data = to_vec(lt::write_resume_data_buf(params));
    if (params.ti) {
        auto const& files = params.ti->files();
        for (auto const index : files.file_range())
            if (!files.pad_file_at(index)) torrent.files.push_back(to_file(files, index));
    }
    return torrent;
}

State state(lt::torrent_status const& status) {
    switch (status.state) {
        case lt::torrent_status::downloading_metadata: return State::FetchingDetails;
        case lt::torrent_status::downloading: return State::Downloading;
        case lt::torrent_status::finished:
        case lt::torrent_status::seeding: return State::Seeding;
        default: return State::Checking;
    }
}

TorrentStatus to_status(std::int64_t id, lt::torrent_status const& status) {
    TorrentStatus out;
    out.id = id;
    out.name = to_string(status.name);
    out.state = state(status);
    out.paused = bool(status.flags & lt::torrent_flags::paused);
    if (status.errc) out.error = to_string(status.errc.message());
    // After a failed write, libtorrent only stops downloading and sets no error.
    else if (status.flags & lt::torrent_flags::upload_mode)
        out.error = "can't write to the download folder. Check its free space and permissions, then resume";
    out.done = status.total_wanted_done;
    out.wanted = status.total_wanted;
    out.download_rate = status.download_payload_rate;
    out.upload_rate = status.upload_payload_rate;
    out.peers = status.num_peers;
    return out;
}

Tracker to_tracker(lt::announce_entry const& entry) {
    Tracker out;
    out.url = to_string(entry.url);
    out.state = TrackerState::NotContacted;
    out.seeds = -1;
    out.downloaders = -1;
    // A tracker is asked once per network address and protocol version. One that works is enough.
    bool updating = false;
    bool failed = false;
    bool working = false;
    std::string failure;
    std::string message;
    for (auto const& endpoint : entry.endpoints) {
        for (auto const& announce : endpoint.info_hashes) {
            out.seeds = std::max(out.seeds, std::int32_t{announce.scrape_complete});
            out.downloaders = std::max(out.downloaders, std::int32_t{announce.scrape_incomplete});
            updating |= announce.updating;
            if (announce.fails > 0) {
                failed = true;
                failure = announce.message.empty() ? announce.last_error.message() : announce.message;
            } else if (announce.start_sent) {
                working = true;
                if (!announce.message.empty()) message = announce.message;
            }
        }
    }
    if (working) out.state = TrackerState::Working;
    else if (updating) out.state = TrackerState::Updating;
    else if (failed) out.state = TrackerState::Failed;
    out.message = to_string(out.state == TrackerState::Failed ? failure : message);
    return out;
}

Connection connection(lt::peer_info const& peer) {
    if (peer.connection_type != lt::peer_info::standard_bittorrent) return Connection::WebSeed;
    if (peer.flags & lt::peer_info::i2p_socket) return Connection::I2p;
    if (peer.flags & lt::peer_info::utp_socket) return Connection::Utp;
    return Connection::Tcp;
}

std::string address(lt::peer_info const& peer) {
    // A peer on I2P has no IP address.
    if (peer.flags & lt::peer_info::i2p_socket) return "I2P";
    auto const host = peer.ip.address().to_string();
    auto const port = std::to_string(peer.ip.port());
    return peer.ip.address().is_v6() ? "[" + host + "]:" + port : host + ":" + port;
}

Peer to_peer(lt::peer_info const& peer) {
    auto const encrypted =
        lt::peer_info::rc4_encrypted | lt::peer_info::plaintext_encrypted | lt::peer_info::ssl_socket;
    Peer out;
    out.address = address(peer);
    out.client = to_string(peer.client);
    out.connection = connection(peer);
    out.incoming = !(peer.flags & lt::peer_info::outgoing_connection);
    out.encrypted = bool(peer.flags & encrypted);
    out.sends = (peer.flags & lt::peer_info::interesting) && !(peer.flags & lt::peer_info::remote_choked);
    out.receives = (peer.flags & lt::peer_info::remote_interested) && !(peer.flags & lt::peer_info::choked);
    out.progress = peer.progress;
    out.download_rate = peer.payload_down_speed;
    out.upload_rate = peer.payload_up_speed;
    return out;
}

Details to_details(std::int64_t id, lt::torrent_handle const& torrent) {
    auto const status = torrent.status(lt::torrent_handle::query_save_path | lt::torrent_handle::query_torrent_file);
    Details out;
    out.id = id;
    out.folder = to_string(status.save_path);
    set_hashes(out, status.info_hashes);
    out.size = 0;
    out.downloaded = status.all_time_download;
    out.uploaded = status.all_time_upload;

    if (auto const info = status.torrent_file.lock()) {
        auto const progress = torrent.file_progress(lt::torrent_handle::piece_granularity);
        auto const priorities = torrent.get_file_priorities();
        auto const& files = info->files();
        out.size = files.total_size();
        for (auto const index : files.file_range()) {
            if (files.pad_file_at(index)) continue;
            auto const position = static_cast<std::size_t>(static_cast<int>(index));
            File file;
            file.info = to_file(files, index);
            file.done = position < progress.size() ? progress[position] : 0;
            // libtorrent leaves out files at the end that have the normal priority.
            auto const priority = position < priorities.size() ? priorities[position] : lt::default_priority;
            file.priority = static_cast<std::uint8_t>(priority);
            out.files.push_back(std::move(file));
        }
    }
    for (auto const& tracker : torrent.trackers()) out.trackers.push_back(to_tracker(tracker));

    std::vector<lt::peer_info> peers;
    torrent.get_peer_info(peers);
    for (auto const& peer : peers) {
        // Until the handshake, it is only an address that may not even answer.
        if (peer.flags & (lt::peer_info::connecting | lt::peer_info::handshake)) continue;
        out.peers.push_back(to_peer(peer));
    }
    return out;
}

Event event(std::int64_t id, EventKind kind, std::string const& subject, std::string const& reason) {
    Event out;
    out.id = id;
    out.kind = kind;
    out.subject = to_string(subject);
    out.reason = to_string(reason);
    return out;
}

// Returns false if the alert isn't worth telling the user about.
bool to_event(lt::alert const* alert, std::int64_t id, Event& out) {
    if (lt::alert_cast<lt::torrent_checked_alert>(alert)) {
        out = event(id, EventKind::Checked, {}, {});
    } else if (lt::alert_cast<lt::torrent_resumed_alert>(alert)) {
        out = event(id, EventKind::Resumed, {}, {});
    } else if (lt::alert_cast<lt::torrent_paused_alert>(alert)) {
        out = event(id, EventKind::Paused, {}, {});
    } else if (lt::alert_cast<lt::metadata_received_alert>(alert)) {
        out = event(id, EventKind::DetailsReceived, {}, {});
    } else if (lt::alert_cast<lt::torrent_finished_alert>(alert)) {
        out = event(id, EventKind::Finished, {}, {});
    } else if (lt::alert_cast<lt::hash_failed_alert>(alert)) {
        out = event(id, EventKind::PieceFailed, {}, {});
    } else if (auto const* tracker = lt::alert_cast<lt::tracker_error_alert>(alert)) {
        std::string const said = tracker->failure_reason();
        out = event(id, EventKind::TrackerFailed, tracker->tracker_url(), said.empty() ? tracker->error.message() : said);
    } else if (auto const* file = lt::alert_cast<lt::file_error_alert>(alert)) {
        out = event(id, EventKind::Stopped, {}, std::string(file->filename()) + ": " + file->error.message());
    } else if (auto const* stopped = lt::alert_cast<lt::torrent_error_alert>(alert)) {
        out = event(id, EventKind::Stopped, {}, stopped->error.message());
    } else {
        return false;
    }
    return true;
}

Problem problem(std::int64_t id, ProblemKind kind, std::string const& subject, lt::error_code const& error) {
    Problem out;
    out.id = id;
    out.kind = kind;
    out.subject = to_string(subject);
    out.reason = to_string(error.message());
    return out;
}
}

Session::Session(SessionOptions const& options) : session_(session_params(options)) {}

void Session::add(std::int64_t id, rust::Slice<const std::uint8_t> resume_data) {
    auto params = lt::read_resume_data(chars(resume_data));
    // Without this, adding a torrent twice returns the first one, and two ids would share it.
    params.flags |= lt::torrent_flags::duplicate_is_error;
    // Set after a failed write. The folder may be fine again by now.
    params.flags &= ~lt::torrent_flags::upload_mode;
    // Resume data doesn't keep this flag of magnet links that select files. Without it, files after the
    // last selected one would be downloaded too.
    if (!params.ti && !params.file_priorities.empty()) params.flags |= lt::torrent_flags::default_dont_download;
    auto const torrent = session_.add_torrent(std::move(params));
    torrents_.emplace(id, torrent);
    ids_.emplace(torrent, id);
}

void Session::pause(std::int64_t id) {
    auto const torrent = torrents_.find(id);
    if (torrent == torrents_.end()) return;
    torrent->second.pause();
    request_resume_data(torrent->second, {});
}

void Session::resume(std::int64_t id) {
    auto const torrent = torrents_.find(id);
    if (torrent == torrents_.end()) return;
    stopped_.erase(id);
    // A torrent that hit an error stays stopped until the error is cleared, and one that couldn't write,
    // such as to a full disk, until it leaves upload mode.
    torrent->second.clear_error();
    torrent->second.unset_flags(lt::torrent_flags::upload_mode);
    torrent->second.resume();
    request_resume_data(torrent->second, {});
}

bool Session::remove(std::int64_t id, bool delete_files) {
    auto const torrent = torrents_.find(id);
    if (torrent == torrents_.end()) return false;
    session_.remove_torrent(torrent->second, delete_files ? lt::session::delete_files : lt::remove_flags_t{});
    if (delete_files) ++pending_requests_;
    new_priorities_.erase(id);
    checked_.erase(id);
    stopped_.erase(id);
    ids_.erase(torrent->second);
    torrents_.erase(torrent);
    return true;
}

void Session::set_file_priority(std::int64_t id, rust::Slice<const std::int32_t> files, std::uint8_t priority) {
    auto const torrent = torrents_.find(id);
    if (torrent == torrents_.end()) return;
    auto& changes = new_priorities_[id];
    bool const waiting = !changes.empty();
    for (auto const file : files) {
        changes[file] = lt::download_priority_t{priority};
        torrent->second.file_priority(lt::file_index_t{file}, lt::download_priority_t{priority});
    }
    // While older changes wait for the disk, the torrent can seem to use the new priorities already, only
    // because the older ones are still to come. An alert follows.
    if (waiting) return;
    // Before the torrent uses the disk, they apply right away and no alert follows.
    if (!has_new_priorities(id, torrent->second)) return;
    new_priorities_.erase(id);
    request_resume_data(torrent->second, {});
}

// Checks if an alert says something that earlier ones about the torrent didn't.
bool Session::is_news(lt::alert const* alert, std::int64_t id) {
    if (lt::alert_cast<lt::torrent_checked_alert>(alert)) checked_.insert(id);
    // Also sent during the check if all files are already there, such as at every start.
    if (lt::alert_cast<lt::torrent_finished_alert>(alert)) return checked_.count(id) != 0;
    if (auto const* file = lt::alert_cast<lt::file_error_alert>(alert)) {
        // The only error that doesn't stop the torrent.
        if (file->error == boost::system::errc::not_enough_memory) return true;
        // Every block that couldn't be written sends one.
        return stopped_.insert(id).second;
    }
    // Follows a file error, which also names the file.
    if (lt::alert_cast<lt::torrent_error_alert>(alert)) return stopped_.insert(id).second;
    return true;
}

// Checks if a torrent uses all priorities that were set.
bool Session::has_new_priorities(std::int64_t id, lt::torrent_handle const& torrent) const {
    auto const changes = new_priorities_.find(id);
    if (changes == new_priorities_.end()) return true;
    auto const current = torrent.get_file_priorities();
    return std::all_of(changes->second.begin(), changes->second.end(), [&](auto const& change) {
        auto const file = static_cast<std::size_t>(change.first);
        return (file < current.size() ? current[file] : lt::default_priority) == change.second;
    });
}

rust::Vec<Details> Session::details(rust::Slice<const std::int64_t> ids) const {
    rust::Vec<Details> details;
    for (auto const id : ids) {
        auto const torrent = torrents_.find(id);
        if (torrent == torrents_.end()) continue;
        auto found = to_details(id, torrent->second);
        // The disk can take a while to apply new priorities. Until then, show what the user chose.
        auto const changes = new_priorities_.find(id);
        if (changes != new_priorities_.end()) {
            for (auto& file : found.files) {
                auto const change = changes->second.find(file.info.index);
                if (change != changes->second.end()) file.priority = static_cast<std::uint8_t>(change->second);
            }
        }
        details.push_back(std::move(found));
    }
    return details;
}

void Session::request_statuses() { session_.post_torrent_updates(); }

void Session::request_changed_resume_data() {
    for (auto const& [id, torrent] : torrents_) request_resume_data(torrent, lt::torrent_handle::only_if_modified);
}

std::size_t Session::pending_requests() const { return pending_requests_ + new_priorities_.size(); }

void Session::suspend() { session_.pause(); }

void Session::request_resume_data(lt::torrent_handle const& torrent, lt::resume_data_flags_t flags) {
    // Flushing first keeps the saved progress from getting ahead of the files.
    torrent.save_resume_data(flags | lt::torrent_handle::save_info_dict | lt::torrent_handle::flush_disk_cache);
    ++pending_requests_;
}

Updates Session::take_updates() {
    Updates updates;
    std::vector<lt::alert*> alerts;
    session_.pop_alerts(&alerts);
    for (auto const* alert : alerts) {
        // Only alerts about a torrent derive from this.
        if (auto const* about = dynamic_cast<lt::torrent_alert const*>(alert)) {
            auto const id = ids_.find(about->handle);
            Event happened;
            if (id != ids_.end() && is_news(alert, id->second) && to_event(alert, id->second, happened))
                updates.events.push_back(std::move(happened));
        }
        if (auto const* changed = lt::alert_cast<lt::state_update_alert>(alert)) {
            for (auto const& status : changed->status) {
                auto const id = ids_.find(status.handle);
                if (id != ids_.end()) updates.statuses.push_back(to_status(id->second, status));
            }
        } else if (auto const* saved = lt::alert_cast<lt::save_resume_data_alert>(alert)) {
            --pending_requests_;
            auto const id = ids_.find(saved->handle);
            if (id == ids_.end()) continue;
            ResumeData resume_data;
            resume_data.id = id->second;
            resume_data.name = to_string(name(saved->params));
            set_hashes(resume_data, saved->params);
            resume_data.data = to_vec(lt::write_resume_data_buf(saved->params));
            updates.resume_data.push_back(std::move(resume_data));
        } else if (auto const* failed = lt::alert_cast<lt::save_resume_data_failed_alert>(alert)) {
            --pending_requests_;
            // Also sent when nothing changed, and for torrents that were just removed.
            auto const id = ids_.find(failed->handle);
            if (failed->error != lt::errors::resume_data_not_modified && id != ids_.end())
                updates.problems.push_back(problem(id->second, ProblemKind::Save, failed->torrent_name(), failed->error));
        } else if (auto const* received = lt::alert_cast<lt::metadata_received_alert>(alert)) {
            if (ids_.count(received->handle) != 0) request_resume_data(received->handle, {});
        } else if (auto const* finished = lt::alert_cast<lt::torrent_finished_alert>(alert)) {
            if (ids_.count(finished->handle) != 0)
                request_resume_data(finished->handle, lt::torrent_handle::only_if_modified);
        } else if (auto const* applied = lt::alert_cast<lt::file_prio_alert>(alert)) {
            auto const id = ids_.find(applied->handle);
            if (id == ids_.end() || new_priorities_.count(id->second) == 0) continue;
            // libtorrent applies changes that come in meanwhile afterwards.
            if (!has_new_priorities(id->second, applied->handle)) continue;
            new_priorities_.erase(id->second);
            request_resume_data(applied->handle, {});
        } else if (auto const* stopped = lt::alert_cast<lt::torrent_error_alert>(alert)) {
            // libtorrent stops the torrent if it can't apply priorities, and sends no file_prio_alert.
            auto const id = ids_.find(stopped->handle);
            if (!stopped->error || id == ids_.end() || new_priorities_.count(id->second) == 0) continue;
            // If the user already changed them back, nothing is wrong with the priorities.
            if (!has_new_priorities(id->second, stopped->handle))
                updates.problems.push_back(
                    problem(id->second, ProblemKind::SetPriority, stopped->torrent_name(), stopped->error));
            new_priorities_.erase(id->second);
            request_resume_data(stopped->handle, {});
        } else if (lt::alert_cast<lt::torrent_deleted_alert>(alert)) {
            --pending_requests_;
        } else if (auto const* kept = lt::alert_cast<lt::torrent_delete_failed_alert>(alert)) {
            --pending_requests_;
            // Without an error, there was nothing to delete: a magnet link still without details has no files.
            if (!kept->error) continue;
            updates.problems.push_back(problem(0, ProblemKind::DeleteFiles, kept->torrent_name(), kept->error));
        } else if (auto const* listen = lt::alert_cast<lt::listen_failed_alert>(alert)) {
            auto const address = listen->address.to_string() + " port " + std::to_string(listen->port);
            updates.problems.push_back(problem(0, ProblemKind::Listen, address, listen->error));
        }
    }
    return updates;
}

rust::String libtorrent_version() { return lt::version(); }

ParsedTorrent parse_torrent_file(rust::Slice<const std::uint8_t> file, rust::Str folder,
                                 rust::Slice<const std::uint8_t> priorities) {
    auto params = lt::load_torrent_buffer(chars(file));
    for (auto const priority : priorities) params.file_priorities.push_back(lt::download_priority_t{priority});
    return parsed(std::move(params), folder);
}

ParsedTorrent parse_magnet_link(rust::Str link, rust::Str folder) {
    return parsed(lt::parse_magnet_uri(std::string(link)), folder);
}

std::unique_ptr<Session> new_session(SessionOptions const& options) { return std::make_unique<Session>(options); }
}
