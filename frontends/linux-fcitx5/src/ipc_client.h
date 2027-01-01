#pragma once

#include <chrono>
#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace azpinyin {

struct CandidateItem {
    std::string label;
    std::string text;
    std::string comment;
};

struct PopupModel {
    bool visible = false;
    std::string preedit;
    std::string language_badge;
    std::string punct_badge;
    std::vector<CandidateItem> candidates;
    int highlighted = 0;
    int page = 0;
    bool has_prev_page = false;
    bool has_next_page = false;
};

struct KeyWithPopupResponse {
    bool handled = false;
    std::string preedit;
    std::optional<std::string> commit_text;
    PopupModel popup;
};

struct StatusResponse {
    bool chinese = true;
    bool chinese_punct = false;
    bool traditional = false;
    bool full_width = false;
};

/// Wire-compatible Unix Domain Socket client for `azpinyin-daemon`.
/// Uses `$XDG_RUNTIME_DIR/azpinyin/ipc.sock` (falling back to `/tmp/azpinyin-<user>.sock`),
/// short socket timeouts, `MSG_NOSIGNAL`, and non-blocking async daemon auto-revive so
/// keystroke handling never stalls the Fcitx5 event loop.
class UnixIpcClient {
public:
    UnixIpcClient() = default;
    ~UnixIpcClient();

    UnixIpcClient(const UnixIpcClient &) = delete;
    UnixIpcClient &operator=(const UnixIpcClient &) = delete;

    std::optional<std::string> sendLine(const std::string &line, bool allow_revive = true);
    void disconnect();

    std::optional<KeyWithPopupResponse> sendKeyWithPopup(
        uint16_t vkey,
        uint32_t codepoint,
        uint8_t mods,
        bool pressed);
    std::optional<StatusResponse> queryStatus();
    std::optional<std::string> queryLayout();
    std::optional<PopupModel> queryPopup();

    static std::string resolveSocketPath();
    static std::string wireEsc(const std::string &s);
    static std::string wireUnesc(const std::string &s);

private:
    bool ensureConnected(bool allow_revive);
    void triggerAsyncDaemonRevive();
    bool writeAll(const char *data, size_t len);
    std::optional<std::string> readLine();

    int fd_ = -1;
    std::string read_buf_;
    std::chrono::steady_clock::time_point last_revive_{};
};

} // namespace azpinyin
