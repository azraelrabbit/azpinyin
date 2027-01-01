#include "ipc_client.h"

#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <pwd.h>
#include <sstream>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

namespace azpinyin {

namespace {

std::vector<std::string> splitTab(const std::string &s) {
    std::vector<std::string> out;
    size_t start = 0;
    while (true) {
        size_t pos = s.find('\t', start);
        if (pos == std::string::npos) {
            out.push_back(s.substr(start));
            break;
        }
        out.push_back(s.substr(start, pos - start));
        start = pos + 1;
    }
    return out;
}

std::string safeUnixUser() {
    const char *env_user = std::getenv("USER");
    if (!env_user || !*env_user) {
        env_user = std::getenv("LOGNAME");
    }
    std::string raw;
    if (env_user && *env_user) {
        raw = env_user;
    } else if (struct passwd *pw = getpwuid(getuid()); pw && pw->pw_name) {
        raw = pw->pw_name;
    } else {
        raw = "default";
    }
    std::string safe;
    safe.reserve(raw.size());
    for (unsigned char ch : raw) {
        if ((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') ||
            (ch >= '0' && ch <= '9') || ch == '_' || ch == '-') {
            safe.push_back(static_cast<char>(ch));
        }
    }
    return safe.empty() ? "default" : safe;
}

bool parsePopupFields(const std::vector<std::string> &parts, size_t base, PopupModel &out) {
    if (parts.size() < base + 10) {
        return false;
    }
    out.visible = parts[base] == "1";
    out.preedit = UnixIpcClient::wireUnesc(parts[base + 1]);
    out.language_badge = UnixIpcClient::wireUnesc(parts[base + 2]);
    out.punct_badge = UnixIpcClient::wireUnesc(parts[base + 3]);
    try {
        out.highlighted = std::stoi(parts[base + 4]);
        out.page = std::stoi(parts[base + 5]);
    } catch (...) {
        out.highlighted = 0;
        out.page = 0;
    }
    out.has_prev_page = parts[base + 6] == "1";
    out.has_next_page = parts[base + 7] == "1";
    // parts[base + 8] is caret rect "x,y,w,h" (unused on Linux since Fcitx5 anchors natively)

    out.candidates.clear();
    const std::string &cand_blob = parts[base + 9];
    if (!cand_blob.empty()) {
        size_t start = 0;
        while (start <= cand_blob.size()) {
            size_t next = cand_blob.find('\x1E', start);
            std::string rec = (next == std::string::npos)
                                  ? cand_blob.substr(start)
                                  : cand_blob.substr(start, next - start);
            if (!rec.empty()) {
                size_t f1 = rec.find('\x1F');
                size_t f2 = (f1 == std::string::npos) ? std::string::npos : rec.find('\x1F', f1 + 1);
                if (f1 != std::string::npos) {
                    CandidateItem item;
                    item.label = UnixIpcClient::wireUnesc(rec.substr(0, f1));
                    if (f2 == std::string::npos) {
                        item.text = UnixIpcClient::wireUnesc(rec.substr(f1 + 1));
                    } else {
                        item.text = UnixIpcClient::wireUnesc(rec.substr(f1 + 1, f2 - f1 - 1));
                        item.comment = UnixIpcClient::wireUnesc(rec.substr(f2 + 1));
                    }
                    out.candidates.push_back(std::move(item));
                }
            }
            if (next == std::string::npos) {
                break;
            }
            start = next + 1;
        }
    }
    return true;
}

} // namespace

UnixIpcClient::~UnixIpcClient() {
    disconnect();
}

std::string UnixIpcClient::resolveSocketPath() {
    if (const char *xdg = std::getenv("XDG_RUNTIME_DIR"); xdg && xdg[0] == '/') {
        std::string base(xdg);
        while (base.size() > 1 && base.back() == '/') {
            base.pop_back();
        }
        std::string candidate = base + "/azpinyin/ipc.sock";
        if (candidate.size() < 96) {
            return candidate;
        }
    }
    return "/tmp/azpinyin-" + safeUnixUser() + ".sock";
}

std::string UnixIpcClient::wireEsc(const std::string &s) {
    std::string out;
    out.reserve(s.size());
    for (char ch : s) {
        switch (ch) {
        case '\\':
            out += "\\\\";
            break;
        case '\t':
            out += "\\t";
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        default:
            out.push_back(ch);
            break;
        }
    }
    return out;
}

std::string UnixIpcClient::wireUnesc(const std::string &s) {
    std::string out;
    out.reserve(s.size());
    for (size_t i = 0; i < s.size(); ++i) {
        if (s[i] == '\\' && i + 1 < s.size()) {
            ++i;
            switch (s[i]) {
            case 't':
                out.push_back('\t');
                break;
            case 'n':
                out.push_back('\n');
                break;
            case 'r':
                out.push_back('\r');
                break;
            case '\\':
                out.push_back('\\');
                break;
            default:
                out.push_back('\\');
                out.push_back(s[i]);
                break;
            }
        } else {
            out.push_back(s[i]);
        }
    }
    return out;
}

void UnixIpcClient::disconnect() {
    if (fd_ >= 0) {
        ::close(fd_);
        fd_ = -1;
    }
    read_buf_.clear();
}

void UnixIpcClient::triggerAsyncDaemonRevive() {
    auto now = std::chrono::steady_clock::now();
    if (last_revive_.time_since_epoch().count() != 0 &&
        std::chrono::duration_cast<std::chrono::milliseconds>(now - last_revive_).count() < 2500) {
        return;
    }
    last_revive_ = now;

    // Double-fork detached spawn so we never block Fcitx5 or leave zombie processes.
    pid_t pid = ::fork();
    if (pid == 0) {
        ::setsid();
        pid_t pid2 = ::fork();
        if (pid2 == 0) {
            std::vector<std::string> candidates;
            if (const char *home = std::getenv("HOME"); home && *home) {
                candidates.push_back(std::string(home) + "/.local/bin/azpinyin-daemon");
            }
            candidates.push_back("/usr/local/bin/azpinyin-daemon");
            candidates.push_back("/usr/bin/azpinyin-daemon");
            for (const auto &path : candidates) {
                if (::access(path.c_str(), X_OK) == 0) {
                    ::execl(path.c_str(), path.c_str(), static_cast<char *>(nullptr));
                }
            }
            ::execlp("azpinyin-daemon", "azpinyin-daemon", static_cast<char *>(nullptr));
            ::_exit(127);
        }
        ::_exit(0);
    } else if (pid > 0) {
        int status = 0;
        ::waitpid(pid, &status, 0);
    }
}

bool UnixIpcClient::ensureConnected(bool allow_revive) {
    if (fd_ >= 0) {
        return true;
    }
    std::string path = resolveSocketPath();
    if (path.size() >= sizeof(sockaddr_un::sun_path)) {
        return false;
    }
    int fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) {
        return false;
    }

    // Tight timeouts protect the compositor/IME event loop against any daemon stall.
    struct timeval tv {};
    tv.tv_sec = 0;
    tv.tv_usec = 300000; // 300 ms
    ::setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    ::setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));

    struct sockaddr_un addr {};
    addr.sun_family = AF_UNIX;
    std::strncpy(addr.sun_path, path.c_str(), sizeof(addr.sun_path) - 1);

    if (::connect(fd, reinterpret_cast<struct sockaddr *>(&addr), sizeof(addr)) != 0) {
        ::close(fd);
        if (allow_revive) {
            triggerAsyncDaemonRevive();
        }
        return false;
    }
    fd_ = fd;
    read_buf_.clear();
    return true;
}

bool UnixIpcClient::writeAll(const char *data, size_t len) {
    size_t sent = 0;
    while (sent < len) {
        ssize_t n = ::send(fd_, data + sent, len - sent, MSG_NOSIGNAL);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        if (n == 0) {
            return false;
        }
        sent += static_cast<size_t>(n);
    }
    return true;
}

std::optional<std::string> UnixIpcClient::readLine() {
    while (true) {
        size_t nl = read_buf_.find('\n');
        if (nl != std::string::npos) {
            std::string line = read_buf_.substr(0, nl);
            if (!line.empty() && line.back() == '\r') {
                line.pop_back();
            }
            read_buf_.erase(0, nl + 1);
            return line;
        }
        char tmp[4096];
        ssize_t n = ::recv(fd_, tmp, sizeof(tmp), 0);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return std::nullopt;
        }
        if (n == 0) {
            return std::nullopt;
        }
        read_buf_.append(tmp, static_cast<size_t>(n));
        if (read_buf_.size() > 262144) {
            return std::nullopt;
        }
    }
}

std::optional<std::string> UnixIpcClient::sendLine(const std::string &line, bool allow_revive) {
    for (int attempt = 0; attempt < 2; ++attempt) {
        if (!ensureConnected(allow_revive && attempt == 0)) {
            return std::nullopt;
        }
        if (writeAll(line.data(), line.size())) {
            if (auto resp = readLine()) {
                return resp;
            }
        }
        disconnect();
    }
    return std::nullopt;
}

std::optional<KeyWithPopupResponse> UnixIpcClient::sendKeyWithPopup(
    uint16_t vkey,
    uint32_t codepoint,
    uint8_t mods,
    bool pressed) {
    std::ostringstream oss;
    oss << "KEYP\t" << vkey << '\t' << codepoint << '\t' << static_cast<int>(mods) << '\t'
        << (pressed ? 1 : 0) << "\t0,0,1,20\n";
    auto resp = sendLine(oss.str(), true);
    if (!resp) {
        return std::nullopt;
    }
    auto parts = splitTab(*resp);
    if (parts.size() < 15 || parts[0] != "KEYPOP") {
        return std::nullopt;
    }
    KeyWithPopupResponse out;
    out.handled = parts[1] == "1";
    out.preedit = wireUnesc(parts[2]);
    if (parts[3] == "1") {
        out.commit_text = wireUnesc(parts[4]);
    }
    parsePopupFields(parts, 5, out.popup);
    return out;
}

std::optional<StatusResponse> UnixIpcClient::queryStatus() {
    auto resp = sendLine("GETSTATUS\n", false);
    if (!resp) {
        return std::nullopt;
    }
    auto parts = splitTab(*resp);
    if (parts.size() < 5 || parts[0] != "STATUS") {
        return std::nullopt;
    }
    StatusResponse st;
    st.chinese = parts[1] == "1";
    st.chinese_punct = parts[2] == "1";
    st.traditional = parts[3] == "1";
    st.full_width = parts[4] == "1";
    return st;
}

std::optional<std::string> UnixIpcClient::queryLayout() {
    auto resp = sendLine("GETTHEME\n", false);
    if (!resp) {
        return std::nullopt;
    }
    auto parts = splitTab(*resp);
    if (parts.size() < 3 || parts[0] != "THEME") {
        return std::nullopt;
    }
    return wireUnesc(parts[2]);
}

std::optional<PopupModel> UnixIpcClient::queryPopup() {
    auto resp = sendLine("GETPOPUP\n", false);
    if (!resp) {
        return std::nullopt;
    }
    auto parts = splitTab(*resp);
    if (parts.size() < 11 || parts[0] != "POPUP") {
        return std::nullopt;
    }
    PopupModel p;
    if (!parsePopupFields(parts, 1, p)) {
        return std::nullopt;
    }
    return p;
}

} // namespace azpinyin
