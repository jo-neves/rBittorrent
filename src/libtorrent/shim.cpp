#include "rbittorrent/src/libtorrent/shim.h"
#include <libtorrent/add_torrent_params.hpp>
#include <libtorrent/bencode.hpp>
#include <libtorrent/create_torrent.hpp>
#include <libtorrent/file_storage.hpp>
#include <libtorrent/peer_info.hpp>
#include <libtorrent/session_params.hpp>
#include <libtorrent/settings_pack.hpp>
#include <libtorrent/torrent_info.hpp>
#include <libtorrent/torrent_status.hpp>
#include <libtorrent/version.hpp>
#include <iterator>
#include <string>
#include <vector>

#if !TORRENT_USE_I2P
#error "libtorrent was built without I2P"
#endif

namespace rbt {
namespace {
lt::session_params loopback_params() {
    lt::settings_pack s;
    s.set_str(lt::settings_pack::listen_interfaces, "127.0.0.1:0");
    s.set_bool(lt::settings_pack::enable_dht, false);
    s.set_bool(lt::settings_pack::enable_lsd, false);
    s.set_bool(lt::settings_pack::enable_upnp, false);
    s.set_bool(lt::settings_pack::enable_natpmp, false);
    s.set_int(lt::settings_pack::out_enc_policy, lt::settings_pack::pe_forced);
    s.set_int(lt::settings_pack::in_enc_policy, lt::settings_pack::pe_forced);
    s.set_int(lt::settings_pack::allowed_enc_level, lt::settings_pack::pe_rc4);
    return lt::session_params(s);
}
}

Client::Client() : session_(loopback_params()) {}

void Client::add(rust::Slice<const std::uint8_t> torrent, rust::Str dir, std::int32_t download_limit) {
    lt::span<char const> bytes(reinterpret_cast<char const*>(torrent.data()),
                               static_cast<std::ptrdiff_t>(torrent.size()));
    lt::add_torrent_params p;
    p.ti = std::make_shared<lt::torrent_info>(bytes, lt::from_span);
    p.save_path = std::string(dir);
    p.download_limit = download_limit;
    p.flags &= ~lt::torrent_flags::auto_managed;
    p.flags &= ~lt::torrent_flags::paused;
    torrent_ = session_.add_torrent(std::move(p));
}
void Client::connect(std::uint16_t port) {
    torrent_.connect_peer({lt::make_address("127.0.0.1"), port});
}
std::uint16_t Client::port() const { return session_.listen_port(); }
bool Client::is_seeding() const { return torrent_.status().is_seeding; }
std::int32_t Client::piece_count() const { return torrent_.torrent_file()->num_pieces(); }
std::int32_t Client::pieces_done() const { return torrent_.status().num_pieces; }
bool Client::have_piece(std::int32_t piece) const { return torrent_.have_piece(lt::piece_index_t(piece)); }
void Client::prioritise_now(std::int32_t piece) { torrent_.set_piece_deadline(lt::piece_index_t(piece), 0); }
std::int32_t Client::encrypted_peers() const {
    std::vector<lt::peer_info> peers;
    torrent_.get_peer_info(peers);
    std::int32_t n = 0;
    for (auto const& p : peers)
        if (p.flags & lt::peer_info::rc4_encrypted) ++n;
    return n;
}
void Client::set_i2p_router(rust::Str host, std::int32_t port) {
    lt::settings_pack s;
    s.set_str(lt::settings_pack::i2p_hostname, std::string(host));
    s.set_int(lt::settings_pack::i2p_port, port);
    session_.apply_settings(std::move(s));
}
rust::String Client::i2p_router() const {
    auto const s = session_.get_settings();
    return s.get_str(lt::settings_pack::i2p_hostname) + ":" + std::to_string(s.get_int(lt::settings_pack::i2p_port));
}

rust::String library_version() { return lt::version(); }
rust::Vec<std::uint8_t> make_torrent(rust::Str file) {
    std::string const path(file);
    lt::file_storage fs;
    lt::add_files(fs, path);
    lt::create_torrent t(fs, 64 * 1024);
    auto const slash = path.find_last_of("/\\");
    lt::set_piece_hashes(t, slash == std::string::npos ? "." : path.substr(0, slash));
    std::vector<char> out;
    lt::bencode(std::back_inserter(out), t.generate());
    rust::Vec<std::uint8_t> bytes;
    bytes.reserve(out.size());
    for (char c : out) bytes.push_back(static_cast<std::uint8_t>(c));
    return bytes;
}
std::unique_ptr<Client> new_client() { return std::make_unique<Client>(); }
}
