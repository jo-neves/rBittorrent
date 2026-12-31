#pragma once
#include "rust/cxx.h"
#include <libtorrent/session.hpp>
#include <libtorrent/torrent_handle.hpp>
#include <cstdint>
#include <memory>

namespace rbt {
class Client {
public:
    Client();
    void add(rust::Slice<const std::uint8_t> torrent, rust::Str dir, std::int32_t download_limit);
    void connect(std::uint16_t port);
    std::uint16_t port() const;
    bool is_seeding() const;
    std::int32_t piece_count() const;
    std::int32_t pieces_done() const;
    bool have_piece(std::int32_t piece) const;
    void prioritise_now(std::int32_t piece);
    std::int32_t encrypted_peers() const;
    void set_i2p_router(rust::Str host, std::int32_t port);
    rust::String i2p_router() const;

private:
    lt::session session_;
    lt::torrent_handle torrent_;
};

rust::String library_version();
rust::Vec<std::uint8_t> make_torrent(rust::Str file);
std::unique_ptr<Client> new_client();
}
