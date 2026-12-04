// A thin, value-only face over libtorrent for the Rust side.
#pragma once

#include <map>
#include <memory>
#include <string>

#include <libtorrent/session.hpp>
#include <libtorrent/torrent_handle.hpp>

#include "rust/cxx.h"

namespace t7 {

struct Config;
struct AddSpec;
struct TorrentMeta;
struct Status;
struct PeerRow;
struct TrackerRow;
struct FileRow;
struct Alert;

class Session {
public:
    explicit Session(libtorrent::session_params params);
    ~Session();

    void apply(Config const& config);
    rust::String add(AddSpec const& spec);
    bool contains(rust::Str id) const;
    void remove(rust::Str id, bool delete_files);
    void pause(rust::Str id) const;
    void resume(rust::Str id) const;
    void recheck(rust::Str id, bool then_pause) const;
    void move_storage(rust::Str id, rust::Str dir) const;
    void set_limits(rust::Str id, int down, int up, int connections) const;
    void set_sequential(rust::Str id, bool on) const;
    void set_file_priorities(rust::Str id, rust::Slice<std::uint8_t const> priorities) const;
    void release_data(rust::Str id) const;
    void add_tracker(rust::Str id, rust::Str url, std::uint8_t tier) const;
    void connect_peer(rust::Str id, rust::Str ip, std::uint16_t port) const;
    void request_resume_data(rust::Str id) const;
    void request_dht_stats() const;
    void post_updates() const;
    TorrentMeta metadata(rust::Str id) const;
    rust::Vec<std::uint8_t> torrent_file(rust::Str id) const;
    rust::Vec<FileRow> files(rust::Str id) const;
    rust::Vec<PeerRow> peers(rust::Str id) const;
    rust::Vec<TrackerRow> trackers(rust::Str id) const;
    rust::Vec<std::uint8_t> piece_map(rust::Str id) const;
    rust::Vec<Alert> pop_alerts(rust::Vec<Status>& updates);
    bool wait_for_alert(int millis);
    std::uint16_t listen_port() const;
    rust::Vec<std::uint8_t> dht_state() const;
    void pause_session();

private:
    libtorrent::torrent_handle find(rust::Str id) const;

    std::unique_ptr<libtorrent::session> session_;
    std::map<std::string, libtorrent::torrent_handle> torrents_;
};

std::unique_ptr<Session> new_session(Config const& config, rust::Slice<std::uint8_t const> dht_state);
TorrentMeta parse_torrent(rust::Slice<std::uint8_t const> data);
TorrentMeta parse_magnet(rust::Str uri);
rust::Vec<std::uint8_t> create_torrent_file(rust::Str path, int piece_length, std::uint8_t version,
                                              bool private_torrent, rust::Vec<rust::String> const& trackers);
rust::String engine_version();

} // namespace t7
