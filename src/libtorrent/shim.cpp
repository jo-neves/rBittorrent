#include "rbittorrent/src/libtorrent/shim.h"
#include <libtorrent/version.hpp>

namespace rbittorrent {
rust::String libtorrent_version() { return lt::version(); }
}
