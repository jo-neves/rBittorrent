#include "shim.h"
#include "rbittorrent/src/libtorrent/mod.rs.h"
#include <libtorrent/add_torrent_params.hpp>
#include <libtorrent/alert_types.hpp>
#include <libtorrent/load_torrent.hpp>
#include <libtorrent/magnet_uri.hpp>
#include <libtorrent/read_resume_data.hpp>
#include <libtorrent/session_params.hpp>
#include <libtorrent/settings_pack.hpp>
#include <libtorrent/torrent_info.hpp>
#include <libtorrent/torrent_status.hpp>
#include <libtorrent/version.hpp>
#include <libtorrent/write_resume_data.hpp>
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
    return lt::session_params(std::move(settings));
}

std::string const& name(lt::add_torrent_params const& params) {
    return params.ti ? params.ti->name() : params.name;
}

ParsedTorrent parsed(lt::add_torrent_params params, rust::Str folder) {
    params.save_path = std::string(folder);
    // Auto-managed torrents are started and stopped by libtorrent's own queue.
    params.flags &= ~(lt::torrent_flags::auto_managed | lt::torrent_flags::paused);

    auto const& hashes = params.ti ? params.ti->info_hashes() : params.info_hashes;
    ParsedTorrent torrent;
    torrent.name = to_string(name(params));
    if (hashes.has_v1()) torrent.info_hash_v1 = to_vec(hashes.v1);
    if (hashes.has_v2()) torrent.info_hash_v2 = to_vec(hashes.v2);
    torrent.resume_data = to_vec(lt::write_resume_data_buf(params));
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
    out.error = status.errc ? to_string(status.errc.message()) : rust::String();
    out.done = status.total_wanted_done;
    out.wanted = status.total_wanted;
    out.download_rate = status.download_payload_rate;
    out.upload_rate = status.upload_payload_rate;
    out.peers = status.num_peers;
    return out;
}

Problem problem(ProblemKind kind, std::string const& subject, lt::error_code const& error) {
    Problem out;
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
    // A torrent that hit an error, such as a full disk, stays stopped until the error is cleared.
    torrent->second.clear_error();
    torrent->second.resume();
    request_resume_data(torrent->second, {});
}

void Session::remove(std::int64_t id, bool delete_files) {
    auto const torrent = torrents_.find(id);
    if (torrent == torrents_.end()) return;
    session_.remove_torrent(torrent->second, delete_files ? lt::session::delete_files : lt::remove_flags_t{});
    ids_.erase(torrent->second);
    torrents_.erase(torrent);
}

void Session::request_statuses() { session_.post_torrent_updates(); }

void Session::request_changed_resume_data() {
    for (auto const& [id, torrent] : torrents_) request_resume_data(torrent, lt::torrent_handle::only_if_modified);
}

std::size_t Session::pending_resume_data() const { return pending_resume_data_; }

void Session::suspend() { session_.pause(); }

void Session::request_resume_data(lt::torrent_handle const& torrent, lt::resume_data_flags_t flags) {
    // Flushing first keeps the saved progress from getting ahead of the files.
    torrent.save_resume_data(flags | lt::torrent_handle::save_info_dict | lt::torrent_handle::flush_disk_cache);
    ++pending_resume_data_;
}

Updates Session::take_updates() {
    Updates updates;
    std::vector<lt::alert*> alerts;
    session_.pop_alerts(&alerts);
    for (auto const* alert : alerts) {
        if (auto const* changed = lt::alert_cast<lt::state_update_alert>(alert)) {
            for (auto const& status : changed->status) {
                auto const id = ids_.find(status.handle);
                if (id != ids_.end()) updates.statuses.push_back(to_status(id->second, status));
            }
        } else if (auto const* saved = lt::alert_cast<lt::save_resume_data_alert>(alert)) {
            --pending_resume_data_;
            auto const id = ids_.find(saved->handle);
            if (id == ids_.end()) continue;
            ResumeData resume_data;
            resume_data.id = id->second;
            resume_data.name = to_string(name(saved->params));
            resume_data.data = to_vec(lt::write_resume_data_buf(saved->params));
            updates.resume_data.push_back(std::move(resume_data));
        } else if (auto const* failed = lt::alert_cast<lt::save_resume_data_failed_alert>(alert)) {
            --pending_resume_data_;
            // Also sent when nothing changed, and for torrents that were just removed.
            if (failed->error != lt::errors::resume_data_not_modified && ids_.count(failed->handle) != 0)
                updates.problems.push_back(problem(ProblemKind::Save, failed->torrent_name(), failed->error));
        } else if (auto const* received = lt::alert_cast<lt::metadata_received_alert>(alert)) {
            if (ids_.count(received->handle) != 0) request_resume_data(received->handle, {});
        } else if (auto const* finished = lt::alert_cast<lt::torrent_finished_alert>(alert)) {
            if (ids_.count(finished->handle) != 0)
                request_resume_data(finished->handle, lt::torrent_handle::only_if_modified);
        } else if (auto const* kept = lt::alert_cast<lt::torrent_delete_failed_alert>(alert)) {
            updates.problems.push_back(problem(ProblemKind::DeleteFiles, kept->torrent_name(), kept->error));
        } else if (auto const* listen = lt::alert_cast<lt::listen_failed_alert>(alert)) {
            auto const address = listen->address.to_string() + " port " + std::to_string(listen->port);
            updates.problems.push_back(problem(ProblemKind::Listen, address, listen->error));
        }
    }
    return updates;
}

rust::String libtorrent_version() { return lt::version(); }

ParsedTorrent parse_torrent_file(rust::Slice<const std::uint8_t> file, rust::Str folder) {
    return parsed(lt::load_torrent_buffer(chars(file)), folder);
}

ParsedTorrent parse_magnet_link(rust::Str link, rust::Str folder) {
    return parsed(lt::parse_magnet_uri(std::string(link)), folder);
}

std::unique_ptr<Session> new_session(SessionOptions const& options) { return std::make_unique<Session>(options); }
}
