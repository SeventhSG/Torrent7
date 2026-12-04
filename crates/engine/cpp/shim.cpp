#include "shim.h"

#include <chrono>
#include <stdexcept>
#include <vector>

#include <libtorrent/add_torrent_params.hpp>
#include <libtorrent/alert_types.hpp>
#include <libtorrent/announce_entry.hpp>
#include <libtorrent/bdecode.hpp>
#include <libtorrent/create_torrent.hpp>
#include <libtorrent/hex.hpp>
#include <libtorrent/load_torrent.hpp>
#include <libtorrent/magnet_uri.hpp>
#include <libtorrent/peer_info.hpp>
#include <libtorrent/read_resume_data.hpp>
#include <libtorrent/session_params.hpp>
#include <libtorrent/torrent_info.hpp>
#include <libtorrent/torrent_status.hpp>
#include <libtorrent/version.hpp>
#include <libtorrent/write_resume_data.hpp>

#include "t7-engine/src/ffi.rs.h"

namespace t7 {

namespace lt = libtorrent;

namespace {

std::string str(rust::Str s) { return std::string(s.data(), s.size()); }

// Names and messages come from strangers, so invalid UTF-8 is replaced rather than thrown on.
rust::String text(std::string const& s) { return rust::String::lossy(s.data(), s.size()); }

rust::Vec<std::uint8_t> bytes(std::vector<char> const& in) {
    rust::Vec<std::uint8_t> out;
    out.reserve(in.size());
    for (char c : in) out.push_back(static_cast<std::uint8_t>(c));
    return out;
}

lt::span<char const> chars(rust::Slice<std::uint8_t const> s) {
    return {reinterpret_cast<char const*>(s.data()), static_cast<std::ptrdiff_t>(s.size())};
}

// The v1 hash when there is one, which is what 0.2.0 used to name its records.
std::string id_of(lt::info_hash_t const& h) {
    if (h.has_v1()) return lt::aux::to_hex(h.v1);
    return lt::aux::to_hex(h.v2);
}

lt::settings_pack pack(Config const& c) {
    lt::settings_pack p;
    p.set_str(lt::settings_pack::listen_interfaces, std::string(c.listen_interfaces));
    p.set_str(lt::settings_pack::user_agent, std::string(c.user_agent));
    p.set_str(lt::settings_pack::peer_fingerprint, lt::generate_fingerprint("T7", 1, 0, 0, 0));
    p.set_bool(lt::settings_pack::enable_dht, c.dht);
    p.set_bool(lt::settings_pack::enable_lsd, c.lsd);
    p.set_bool(lt::settings_pack::enable_upnp, c.upnp);
    p.set_bool(lt::settings_pack::enable_natpmp, c.natpmp);
    p.set_bool(lt::settings_pack::enable_incoming_utp, c.utp);
    p.set_bool(lt::settings_pack::enable_outgoing_utp, c.utp);

    int policy = lt::settings_pack::pe_enabled;
    if (c.encryption == 1) policy = lt::settings_pack::pe_forced;
    p.set_int(lt::settings_pack::in_enc_policy, policy);
    p.set_int(lt::settings_pack::out_enc_policy, policy);
    p.set_int(lt::settings_pack::allowed_enc_level,
              c.encryption == 1 ? lt::settings_pack::pe_rc4 : lt::settings_pack::pe_both);
    p.set_bool(lt::settings_pack::prefer_rc4, c.encryption == 0);

    p.set_int(lt::settings_pack::connections_limit, c.connections);
    p.set_int(lt::settings_pack::connection_speed, c.connection_speed);
    p.set_int(lt::settings_pack::download_rate_limit, c.down_limit);
    p.set_int(lt::settings_pack::upload_rate_limit, c.up_limit);
    p.set_int(lt::settings_pack::max_queued_disk_bytes, c.disk_queue_bytes);
    p.set_int(lt::settings_pack::alert_mask,
              lt::alert_category::error | lt::alert_category::storage | lt::alert_category::status |
                  lt::alert_category::port_mapping);
    return p;
}

TorrentMeta describe(lt::add_torrent_params const& atp) {
    TorrentMeta m{};
    lt::info_hash_t const hashes = atp.ti ? atp.ti->info_hashes() : atp.info_hashes;
    m.id = rust::String(id_of(hashes));
    m.has_v1 = hashes.has_v1();
    m.has_v2 = hashes.has_v2();
    m.name = text(atp.ti ? atp.ti->name() : atp.name);
    for (auto const& t : atp.trackers) m.trackers.push_back(text(t));
    for (auto const& u : atp.url_seeds) m.web_seeds.push_back(text(u));
    m.comment = text(atp.comment);
    if (!atp.ti) return m;

    auto const& ti = *atp.ti;
    auto const& fs = ti.layout();
    m.private_torrent = ti.priv();
    m.piece_length = ti.piece_length();
    m.pieces = ti.num_pieces();
    m.file_slots = fs.num_files();
    int real = 0;
    std::int64_t total = 0;
    bool nested = false;
    for (auto const i : fs.file_range()) {
        if (fs.pad_file_at(i)) continue;
        FileMeta f{};
        f.index = static_cast<int>(i);
        std::string const path = fs.file_path(i);
        nested = nested || path.find_first_of("/\\") != std::string::npos;
        f.path = text(path);
        f.size = fs.file_size(i);
        total += f.size;
        ++real;
        m.files.push_back(std::move(f));
    }
    m.multi_file = real > 1 || nested;
    m.total_size = total;
    return m;
}

Status snapshot(lt::torrent_status const& s) {
    Status r{};
    r.id = rust::String(id_of(s.info_hashes));
    r.name = text(s.name);
    r.save_path = text(s.save_path);
    r.state = static_cast<std::uint8_t>(s.state);
    r.paused = bool(s.flags & lt::torrent_flags::paused);
    r.has_metadata = s.has_metadata;
    r.finished = s.is_finished;
    r.seeding = s.is_seeding;
    r.moving = s.moving_storage;
    r.progress = s.progress;
    r.total_wanted = s.total_wanted;
    r.total_wanted_done = s.total_wanted_done;
    r.session_download = s.total_payload_download;
    r.session_upload = s.total_payload_upload;
    r.down_rate = s.download_payload_rate;
    r.up_rate = s.upload_payload_rate;
    r.seeds = s.num_seeds;
    r.peers = s.num_peers;
    r.connections = s.num_connections;
    r.candidates = s.list_peers;
    if (s.errc) r.error = text(s.errc.message());
    return r;
}

} // namespace

Session::Session(lt::session_params params)
    : session_(std::make_unique<lt::session>(std::move(params))) {}

Session::~Session() = default;

std::unique_ptr<Session> new_session(Config const& config, rust::Slice<std::uint8_t const> dht_state) {
    lt::session_params params;
    if (!dht_state.empty()) {
        // Only the routing table is taken from disk; settings always come from the app.
        try {
            params.dht_state = lt::read_session_params(chars(dht_state), lt::session::save_dht_state).dht_state;
        } catch (std::exception const&) {
        }
    }
    params.settings = pack(config);
    return std::make_unique<Session>(std::move(params));
}

void Session::apply(Config const& config) { session_->apply_settings(pack(config)); }

lt::torrent_handle Session::find(rust::Str id) const {
    auto const it = torrents_.find(str(id));
    if (it == torrents_.end() || !it->second.is_valid()) return {};
    return it->second;
}

rust::String Session::add(AddSpec const& spec) {
    lt::add_torrent_params atp;
    bool resumed = false;
    if (!spec.resume.empty()) {
        lt::error_code ec;
        auto parsed = lt::read_resume_data(
            chars(rust::Slice<std::uint8_t const>(spec.resume.data(), spec.resume.size())), ec);
        if (!ec) {
            atp = std::move(parsed);
            resumed = true;
        }
    }
    if (!spec.torrent.empty()) {
        auto loaded = lt::load_torrent_buffer(
            chars(rust::Slice<std::uint8_t const>(spec.torrent.data(), spec.torrent.size())),
            lt::load_torrent_limits{});
        if (resumed) {
            // Resume data without its own metadata still knows which pieces are on disk.
            if (!atp.ti) atp.ti = loaded.ti;
        } else {
            atp = std::move(loaded);
        }
    } else if (!resumed) {
        if (spec.magnet.empty()) throw std::runtime_error("nothing to add");
        atp = lt::parse_magnet_uri(std::string(spec.magnet));
    }

    atp.save_path = std::string(spec.save_path);
    // The app runs its own queue, so libtorrent must not start or stop things by itself.
    atp.flags &= ~(lt::torrent_flags::auto_managed | lt::torrent_flags::paused |
                   lt::torrent_flags::upload_mode | lt::torrent_flags::sequential_download);
    atp.flags |= lt::torrent_flags::duplicate_is_error;
    if (spec.paused) atp.flags |= lt::torrent_flags::paused;
    if (spec.hold_data) atp.flags |= lt::torrent_flags::upload_mode;
    if (spec.sequential) atp.flags |= lt::torrent_flags::sequential_download;
    atp.flags &= ~lt::torrent_flags::stop_when_ready;
    if (spec.stop_when_ready) atp.flags |= lt::torrent_flags::stop_when_ready;
    if (spec.want_nothing) atp.flags |= lt::torrent_flags::default_dont_download;
    atp.download_limit = spec.down_limit > 0 ? spec.down_limit : -1;
    atp.upload_limit = spec.up_limit > 0 ? spec.up_limit : -1;
    atp.max_connections = spec.max_connections;
    if (!spec.file_priorities.empty()) {
        atp.file_priorities.clear();
        for (auto const p : spec.file_priorities)
            atp.file_priorities.push_back(lt::download_priority_t{p});
    }
    for (auto const& t : spec.trackers) atp.trackers.push_back(std::string(t));

    lt::torrent_handle h = session_->add_torrent(std::move(atp));
    std::string const id = id_of(h.info_hashes());
    torrents_[id] = h;
    return rust::String(id);
}

bool Session::contains(rust::Str id) const { return find(id).is_valid(); }

void Session::remove(rust::Str id, bool delete_files) {
    auto const h = find(id);
    if (h.is_valid())
        session_->remove_torrent(h, delete_files ? lt::session::delete_files : lt::remove_flags_t{});
    torrents_.erase(str(id));
}

void Session::pause(rust::Str id) const {
    auto const h = find(id);
    if (h.is_valid()) h.pause(lt::torrent_handle::graceful_pause);
}

void Session::resume(rust::Str id) const {
    auto const h = find(id);
    if (!h.is_valid()) return;
    h.clear_error();
    h.resume();
}

void Session::recheck(rust::Str id, bool then_pause) const {
    auto const h = find(id);
    if (!h.is_valid()) return;
    h.clear_error();
    h.force_recheck();
    // A paused torrent is not checked, so it runs for the check and stops after it.
    if (then_pause) h.set_flags(lt::torrent_flags::stop_when_ready, lt::torrent_flags::stop_when_ready);
    h.resume();
}

void Session::move_storage(rust::Str id, rust::Str dir) const {
    auto const h = find(id);
    if (h.is_valid()) h.move_storage(str(dir), lt::move_flags_t::fail_if_exist);
}

void Session::set_limits(rust::Str id, int down, int up, int connections) const {
    auto const h = find(id);
    if (!h.is_valid()) return;
    h.set_download_limit(down > 0 ? down : -1);
    h.set_upload_limit(up > 0 ? up : -1);
    h.set_max_connections(connections);
}

void Session::set_sequential(rust::Str id, bool on) const {
    auto const h = find(id);
    if (!h.is_valid()) return;
    h.set_flags(on ? lt::torrent_flags::sequential_download : lt::torrent_flags_t{},
                lt::torrent_flags::sequential_download);
}

void Session::set_file_priorities(rust::Str id, rust::Slice<std::uint8_t const> priorities) const {
    auto const h = find(id);
    if (!h.is_valid()) return;
    std::vector<lt::download_priority_t> out;
    out.reserve(priorities.size());
    for (auto const p : priorities) out.push_back(lt::download_priority_t{p});
    h.prioritize_files(out);
}

void Session::release_data(rust::Str id) const {
    auto const h = find(id);
    if (h.is_valid()) h.unset_flags(lt::torrent_flags::upload_mode);
}

void Session::add_tracker(rust::Str id, rust::Str url, std::uint8_t tier) const {
    auto const h = find(id);
    if (!h.is_valid()) return;
    lt::announce_entry entry(str(url));
    entry.tier = tier;
    h.add_tracker(entry);
}

void Session::connect_peer(rust::Str id, rust::Str ip, std::uint16_t port) const {
    auto const h = find(id);
    if (!h.is_valid()) return;
    lt::error_code ec;
    auto const address = lt::make_address(str(ip), ec);
    if (!ec) h.connect_peer(lt::tcp::endpoint(address, port));
}

void Session::request_resume_data(rust::Str id) const {
    auto const h = find(id);
    if (h.is_valid())
        h.save_resume_data(lt::torrent_handle::save_info_dict | lt::torrent_handle::flush_disk_cache);
}

void Session::request_dht_stats() const { session_->post_dht_stats(); }

void Session::post_updates() const {
    session_->post_torrent_updates(lt::torrent_handle::query_name | lt::torrent_handle::query_save_path);
}

TorrentMeta Session::metadata(rust::Str id) const {
    auto const h = find(id);
    if (!h.is_valid()) throw std::runtime_error("no such torrent");
    auto const ti = h.torrent_file();
    if (!ti) throw std::runtime_error("metadata is not here yet");
    lt::add_torrent_params atp;
    atp.ti = std::make_shared<lt::torrent_info>(*ti);
    for (auto const& t : h.trackers()) atp.trackers.push_back(t.url);
    return describe(atp);
}

rust::Vec<std::uint8_t> Session::torrent_file(rust::Str id) const {
    auto const h = find(id);
    if (!h.is_valid()) throw std::runtime_error("no such torrent");
    auto const ti = h.torrent_file();
    if (!ti) throw std::runtime_error("metadata is not here yet");
    lt::add_torrent_params atp;
    atp.ti = std::make_shared<lt::torrent_info>(*ti);
    for (auto const& t : h.trackers()) {
        atp.trackers.push_back(t.url);
        atp.tracker_tiers.push_back(t.tier);
    }
    return bytes(lt::write_torrent_file_buf(atp, lt::write_flags::allow_missing_piece_layer));
}

rust::Vec<FileRow> Session::files(rust::Str id) const {
    rust::Vec<FileRow> out;
    auto const h = find(id);
    if (!h.is_valid()) return out;
    auto const ti = h.torrent_file();
    if (!ti) return out;
    auto const& fs = ti->layout();
    auto const done = h.file_progress(lt::torrent_handle::piece_granularity);
    auto const priorities = h.get_file_priorities();
    for (auto const i : fs.file_range()) {
        if (fs.pad_file_at(i)) continue;
        auto const n = static_cast<std::size_t>(static_cast<int>(i));
        FileRow f{};
        f.index = static_cast<int>(i);
        f.path = text(fs.file_path(i));
        f.size = fs.file_size(i);
        f.done = n < done.size() ? done[n] : 0;
        f.priority = n < priorities.size() ? static_cast<std::uint8_t>(priorities[n]) : 4;
        out.push_back(std::move(f));
    }
    return out;
}

rust::Vec<PeerRow> Session::peers(rust::Str id) const {
    rust::Vec<PeerRow> out;
    auto const h = find(id);
    if (!h.is_valid()) return out;
    std::vector<lt::peer_info> list;
    h.get_peer_info(list);
    for (auto const& p : list) {
        if (p.flags & (lt::peer_info::connecting | lt::peer_info::handshake)) continue;
        PeerRow r{};
        auto const endpoint = p.remote_endpoint();
        auto const address = endpoint.address().to_string();
        r.address = rust::String((endpoint.address().is_v6() ? "[" + address + "]" : address) + ":" +
                                 std::to_string(endpoint.port()));
        r.client = text(p.client);
        r.progress = p.progress;
        r.down_rate = p.payload_down_speed;
        r.up_rate = p.payload_up_speed;
        r.incoming = !(p.flags & lt::peer_info::outgoing_connection);
        r.encrypted = bool(p.flags & (lt::peer_info::rc4_encrypted | lt::peer_info::plaintext_encrypted));
        r.utp = bool(p.flags & lt::peer_info::utp_socket);
        r.web_seed = bool(p.connection_type & lt::peer_info::web_seed);
        out.push_back(std::move(r));
    }
    return out;
}

rust::Vec<TrackerRow> Session::trackers(rust::Str id) const {
    rust::Vec<TrackerRow> out;
    auto const h = find(id);
    if (!h.is_valid()) return out;
    for (auto const& t : h.trackers()) {
        TrackerRow r{};
        r.url = text(t.url);
        r.tier = t.tier;
        for (auto const& endpoint : t.endpoints) {
            for (auto const& a : endpoint.info_hashes) {
                r.updating = r.updating || a.updating;
                r.working = r.working || (a.fails == 0 && a.scrape_complete >= 0);
                if (r.message.empty() && !a.message.empty()) r.message = text(a.message);
                if (r.message.empty() && a.last_error) r.message = text(a.last_error.message());
            }
        }
        out.push_back(std::move(r));
    }
    return out;
}

rust::Vec<std::uint8_t> Session::piece_map(rust::Str id) const {
    rust::Vec<std::uint8_t> out;
    auto const h = find(id);
    if (!h.is_valid()) return out;
    auto const s = h.status(lt::torrent_handle::query_pieces);
    auto const ti = h.torrent_file();
    if (!ti) return out;
    int const count = ti->num_pieces();
    out.reserve(static_cast<std::size_t>(count));
    for (int i = 0; i < count; ++i) {
        // A seed may report no bitfield at all, which means it has everything.
        bool const have = s.pieces.size() == 0 ? s.is_seeding
                                               : i < s.pieces.size() && s.pieces.get_bit(lt::piece_index_t{i});
        out.push_back(have ? 1 : 0);
    }
    return out;
}

rust::Vec<Alert> Session::pop_alerts(rust::Vec<Status>& updates) {
    std::vector<lt::alert*> raw;
    session_->pop_alerts(&raw);
    rust::Vec<Alert> out;
    auto emit = [&out](std::uint8_t kind, std::string const& id, std::string const& message) {
        Alert a{};
        a.kind = kind;
        a.id = rust::String(id);
        a.message = text(message);
        out.push_back(std::move(a));
    };
    auto of = [](lt::torrent_handle const& h) {
        return h.is_valid() ? id_of(h.info_hashes()) : std::string();
    };
    for (lt::alert* alert : raw) {
        if (auto const* a = lt::alert_cast<lt::state_update_alert>(alert)) {
            for (auto const& st : a->status) updates.push_back(snapshot(st));
        } else if (auto const* a = lt::alert_cast<lt::save_resume_data_alert>(alert)) {
            emit(1, id_of(a->params.info_hashes), "");
            out.back().data = bytes(lt::write_resume_data_buf(a->params));
        } else if (auto const* a = lt::alert_cast<lt::save_resume_data_failed_alert>(alert)) {
            emit(2, of(a->handle), a->error.message());
        } else if (auto const* a = lt::alert_cast<lt::metadata_received_alert>(alert)) {
            emit(3, of(a->handle), "");
        } else if (auto const* a = lt::alert_cast<lt::torrent_error_alert>(alert)) {
            emit(4, of(a->handle), a->error.message());
        } else if (auto const* a = lt::alert_cast<lt::file_error_alert>(alert)) {
            emit(4, of(a->handle), a->error.message());
        } else if (auto const* a = lt::alert_cast<lt::storage_moved_alert>(alert)) {
            emit(5, of(a->handle), a->storage_path());
        } else if (auto const* a = lt::alert_cast<lt::storage_moved_failed_alert>(alert)) {
            emit(6, of(a->handle), a->error.message());
        } else if (auto const* a = lt::alert_cast<lt::listen_failed_alert>(alert)) {
            emit(7, "", a->message());
        } else if (lt::alert_cast<lt::portmap_alert>(alert)) {
            emit(8, "", "");
        } else if (auto const* a = lt::alert_cast<lt::dht_stats_alert>(alert)) {
            std::int64_t nodes = 0;
            for (auto const& bucket : a->routing_table) nodes += bucket.num_nodes;
            emit(9, "", "");
            out.back().number = nodes;
        } else if (auto const* a = lt::alert_cast<lt::listen_succeeded_alert>(alert)) {
            emit(10, "", "");
            out.back().number = a->port;
        }
    }
    return out;
}

bool Session::wait_for_alert(int millis) {
    return session_->wait_for_alert(std::chrono::milliseconds(millis));
}

std::uint16_t Session::listen_port() const { return session_->listen_port(); }

rust::Vec<std::uint8_t> Session::dht_state() const {
    return bytes(lt::write_session_params_buf(session_->session_state(lt::session::save_dht_state),
                                              lt::session::save_dht_state));
}

void Session::pause_session() { session_->pause(); }

TorrentMeta parse_torrent(rust::Slice<std::uint8_t const> data) {
    return describe(lt::load_torrent_buffer(chars(data), lt::load_torrent_limits{}));
}

TorrentMeta parse_magnet(rust::Str uri) { return describe(lt::parse_magnet_uri(str(uri))); }

rust::Vec<std::uint8_t> create_torrent_file(rust::Str path, int piece_length, std::uint8_t version,
                                              bool private_torrent, rust::Vec<rust::String> const& trackers) {
    std::string const full = str(path);
    lt::create_flags_t flags{};
    if (version == 1) flags = lt::create_torrent::v1_only;
    if (version == 2) flags = lt::create_torrent::v2_only;
    lt::create_torrent creator(lt::list_files(full), piece_length, flags);
    auto const slash = full.find_last_of("/\\");
    creator.set_priv(private_torrent);
    int tier = 0;
    for (auto const& url : trackers) creator.add_tracker(std::string(url), tier++);
    lt::set_piece_hashes(creator, slash == std::string::npos ? "." : full.substr(0, slash));
    return bytes(creator.generate_buf());
}

rust::String engine_version() { return rust::String(lt::version()); }

} // namespace t7
