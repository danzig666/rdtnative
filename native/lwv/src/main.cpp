// SPDX-License-Identifier: GPL-3.0-or-later
// lwv-page: one web page in a process of its own, for rdtnative's page screen.
//
// Lightwebview loads, runs and lays the page out; this program turns the result into rectangles, glyphs
// and pictures (paint.cpp) and writes them to standard output (wire.hpp). Commands come as lines on
// standard input; when that ends, so does the program. A page that crashes, hangs or eats the memory
// takes this process with it, not the app.
//
//   engine thread   the browser and the page: scripts, layout, painting
//   command thread  standard input; scrolling and moving the focus need no engine thread, so they
//                   work while a script runs
//
// The remote's focus (move_focus) and the engine loop follow Lightwebview's webview/src/webview.cpp
// (GPL-3.0-or-later).
#include <fcntl.h>
#include <malloc.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <map>
#include <mutex>
#include <optional>
#include <set>
#include <sstream>
#include <thread>

#include "blocker.hpp"
#include "lightwebview.hpp"
#include "lightwebview_render.hpp"
#include "net_rules.hpp"
#include "paint.hpp"
#include "pictures.hpp"
#include "text.hpp"
#include "wire.hpp"

using namespace helper;
using Clock = std::chrono::steady_clock;
using std::chrono::milliseconds;

namespace {

// A desktop browser's, as Lightwebview's own viewer has it.
constexpr const char *kUserAgent = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
constexpr size_t kMostBody = 24u << 20;

long resident_kb() {
    long pages = 0;
    if (FILE *f = std::fopen("/proc/self/statm", "r")) {
        if (std::fscanf(f, "%*d %ld", &pages) != 1) pages = 0;
        std::fclose(f);
    }
    return pages * (sysconf(_SC_PAGESIZE) / 1024);
}

// What the TV could still give to programs, in kB (-1: not known).
long available_kb() {
    long kb = -1;
    if (FILE *f = std::fopen("/proc/meminfo", "r")) {
        char line[128];
        while (std::fgets(line, sizeof line, f) != nullptr)
            if (std::sscanf(line, "MemAvailable: %ld", &kb) == 1) break;
        std::fclose(f);
    }
    return kb;
}


std::string escaped(const std::string &s) {
    std::string out;
    for (const char c : s) {
        if (c == '<') out += "&lt;";
        else if (c == '&') out += "&amp;";
        else if (c == '"') out += "&quot;";
        else out += c;
    }
    return out;
}

struct Setup {
    std::string fonts, app_fonts, cache;
    int width = 1920, height = 1080, css_width = 960;
    bool images = true, scripts = true, ads = false, local = false;
    long most_kb = 300 * 1024;
};

class Helper {
 public:
    Helper(Setup s, int out) : set_(std::move(s)), wire_(out), painter_(text_, wire_) { sizes(); }

    int run() {
        if (!text_.load(set_.fonts, set_.app_fonts)) {
            wire_.event("{\"t\":\"fatal\",\"error\":" + json_text("no fonts in " + set_.fonts) + "}");
            return 2;
        }
        lwv::Options o;
        o.user_agent = kUserAgent;
        o.viewport_width = css_w_;
        o.viewport_height = css_h_;
        o.load_images = set_.images;
        o.scripts = set_.scripts;
        o.memory_limit = 128u << 20;
        o.max_frames = 4;
        o.timeout_ms = 20000;
        o.script_timeout_ms = 6000;
        o.max_response_bytes = kMostBody;
        o.cache_dir = set_.cache;
        o.cache_bytes = 24 << 20;
        if (!set_.local) o.allow_address = public_address;
        images_ = set_.images;
        blocking_ = !set_.ads;
        blocker_.load(set_.fonts + "/blocklist");
        o.on_request = [this](const lwv::RequestInfo &r) {
            if (r.kind == lwv::RequestKind::Image && !images_) return false;
            if (r.kind == lwv::RequestKind::Document || !blocking_) return true;
            // (A frame's request names the frame itself.)
            const bool no = blocker_.loaded() ? blocker_.blocks(r.kind, r.url, r.kind == lwv::RequestKind::Frame ? at_ : r.frame_url) : ad_host(host_of(r.url));
            if (verbose_) std::fprintf(stderr, "%s %s %s %.500s\n", no ? "blocked" : "allowed", lwv::kind_name(r.kind), at_.c_str(), r.url.c_str());
            return !no;
        };
        o.page_css = [this](const std::string &url) {
            if (!blocking_) return std::string();
            if (url == at_ || url == hides_for_) return hides_;
            return blocker_.hiding(url, "");
        };
        o.on_navigation = [this](const std::string &url) {
            if (!(set_.local && host_of(url) == "127.0.0.1") && elsewhere(url)) {
                wire_.event("{\"t\":\"elsewhere\",\"url\":" + json_text(url) + "}");
                return false;
            }
            return true;
        };
        o.on_document = [this](const std::string &url, long status, const std::string &type, std::string &body) { document(url, status, type, body); };
        o.on_waiting = [this] { early(); };
        o.on_load_started = [this](const std::string &url) {
            leaving_ = false;
            left_[at_] = page_ ? page_->scroll_y() : 0;
            at_ = url;
            back_to_ = 0;
            if (returning_.exchange(false))
                if (const auto it = left_.find(url); it != left_.end()) back_to_ = it->second;
            back_until_ = Clock::now() + milliseconds(12000);
            fetching_ = true;
            failed_ = false;
            wire_.event("{\"t\":\"start\",\"url\":" + json_text(url) + "}");
        };
        o.on_load_finished = [this](const std::string &url, const std::string &error) {
            fetching_ = false;
            if (leaving_) return;  // given up for another
            if (error.empty() && failed_) return;  // the empty page in place of one that did not come
            failed_ = !error.empty();
            if (error.empty()) at_ = url;
            wire_.event("{\"t\":\"" + std::string(error.empty() ? "done" : "error") + "\",\"url\":" + json_text(url) + ",\"error\":" + json_text(error) + "}");
        };
        o.on_url_changed = [this](const std::string &url) {
            at_ = url;
            wire_.event("{\"t\":\"url\",\"url\":" + json_text(url) + "}");
        };
        const bool verbose = verbose_ = std::getenv("LWV_PAGE_LOG") != nullptr;
        o.on_console = [verbose](const std::string &level, const std::string &text) {
            if (verbose) std::fprintf(stderr, "console %s: %.500s\n", level.c_str(), text.c_str());
        };
        browser_ = std::make_unique<lwv::Browser>(o);
        page_ = std::make_unique<lwv::render::Page>(*browser_, text_, pictures_);
        wire_.event("{\"t\":\"ready\"}");
        std::thread([this] { commands(); }).detach();
        loop();
    }

 private:
    void sizes() {
        zoom_ = static_cast<float>(set_.width) / static_cast<float>(set_.css_width);
        css_w_ = set_.css_width;
        css_h_ = std::max(1, static_cast<int>(std::lround(static_cast<float>(set_.height) / zoom_.load())));
    }

    void document(const std::string &url, long status, const std::string &type, std::string &body) {
        at_ = hides_for_ = url;  // (redirected, perhaps)
        hides_.clear();
        hidden_later_.clear();
        looked_ = 0;
        came_ = Clock::now();
        std::string kind = type.substr(0, type.find(';'));
        while (!kind.empty() && kind.back() == ' ') kind.pop_back();
        std::transform(kind.begin(), kind.end(), kind.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
        fetching_ = false;
        fresh_ = true;
        find_section_ = true;
        early_gap_ = milliseconds(700);
        waited_ = {};
        const auto is = [&](const char *p) { return kind.rfind(p, 0) == 0; };
        wire_.event("{\"t\":\"document\",\"url\":" + json_text(url) + ",\"status\":" + std::to_string(status) + ",\"type\":" + json_text(kind) + "}");
        if (is("image/") && !is("image/svg")) {
            body = "<!doctype html><body style='margin:0;background:#111;text-align:center'><img style='max-width:100%' src=\"" + escaped(url) + "\">";
        } else if (is("video/") || is("audio/") || (is("application/") && kind.find("html") == std::string::npos && kind.find("xml") == std::string::npos && kind.find("json") == std::string::npos)) {
            body.clear();
            wire_.event("{\"t\":\"unsupported\",\"url\":" + json_text(url) + ",\"type\":" + json_text(kind) + "}");
        } else {
            to_utf8(type, body);
            if (is("text/plain") || kind.find("json") != std::string::npos) body = "<!doctype html><pre style='white-space:pre-wrap'>" + escaped(body) + "</pre>";
            else if (blocking_) hides_ = blocker_.hiding(url, body);
        }
    }

    [[noreturn]] void loop() {
        auto last = Clock::now() - std::chrono::seconds(1), drawn = last, weighed = last;
        milliseconds gap(30);
        for (;;) {
            if (paused_) {
                std::unique_lock<std::mutex> lock(pause_mutex_);
                pause_cv_.wait(lock, [this] { return !paused_; });
            }
            browser_->run_for(8);
            const auto now = Clock::now();
            if (now - drawn >= milliseconds(60)) {
                drawn = now;
                if (page_->update_canvases()) painter_.canvases();
            }
            const bool hurry = hurry_.exchange(false);
            // (A page that is being left is not worth drawing again: the next one waits for that.)
            if (!leaving_ && (now - last >= gap || hurry || page_->nears_edge())) {
                last = now;
                if (page_->update() || repaint_.exchange(false)) {
                    if (fresh_) {  // a new document starts at its top (or at its #section)
                        fresh_ = false;
                        page_->scroll_to(0, 0);
                        page_->update();
                    }
                    if (find_section_) {
                        find_section_ = false;
                        if (back_to_ <= 0 && page_->scroll_y() <= 0) section(at_);
                        page_->update();
                    }
                    painter_.paint(*page_->display_list(), zoom_);
                    waited_ = Clock::now();
                    if (verbose_) std::fprintf(stderr, "%6ld ms: %zu ops, %.0f high, %ld kB\n", static_cast<long>(std::chrono::duration_cast<milliseconds>(Clock::now() - born_).count()), page_->display_list()->ops.size(), static_cast<double>(page_->display_list()->height), resident_kb());
                    tell_title();
                }
                page_->update_focus_list();  // (wheel_is_ours() goes by it)
                // A page with much going on would otherwise be laid out again nonstop: at most a quarter of a core.
                gap = std::clamp(std::chrono::duration_cast<milliseconds>((Clock::now() - now) * 3), milliseconds(30), milliseconds(1000));
            }
            hide_later();
            come_back();
            tell();
            if (now - weighed >= milliseconds(500)) {
                weighed = now;
                const long kb = resident_kb(), left = available_kb();
                // Too much of its own, or a large part of what the TV has when that runs out.
                if (kb > set_.most_kb || (left >= 0 && left < 70 * 1024 && kb > 90 * 1024)) {
                    wire_.event("{\"t\":\"fatal\",\"error\":\"memory\",\"kb\":" + std::to_string(kb) + "}");
                    _exit(3);
                }
            }
        }
    }

    void tell_title() {
        const std::string t = browser_->title();
        if (t == title_) return;
        title_ = t;
        wire_.event("{\"t\":\"title\",\"title\":" + json_text(t) + "}");
    }

    // Within the loading of a document, before and between its scripts: what there is of it is shown, as they can take
    // seconds here. Once its style sheets are there, then every now and then.
    void early() {
        if (leaving_ || paused_) return;
        const auto now = Clock::now();
        std::optional<std::pair<float, float>> at;
        {
            std::lock_guard<std::mutex> lock(click_mutex_);
            at = click_;
        }
        if (at && !fresh_)
            if (const std::string to = page_->link_at(at->first, at->second); !to.empty()) {
                {
                    std::lock_guard<std::mutex> lock(click_mutex_);
                    click_.reset();
                }
                return leave_for(to);
            }
        if (!fresh_ && now - waited_ < early_gap_ && !page_->nears_edge()) return;
        if (fresh_ && now - waited_ < milliseconds(30)) return;
        waited_ = now;
        if (!page_->update()) return;
        const auto dl = page_->display_list();
        // Next to nothing without its scripts: the page before stays until there is more.
        if (fresh_ && dl->ops.size() < 40) {
            repaint_ = true;
            waited_ = now + milliseconds(400);
            return;
        }
        if (fresh_) {
            fresh_ = false;
            page_->scroll_to(0, 0);
        }
        painter_.paint(*dl, zoom_);
        page_->update_focus_list();
        tell_title();
        if (verbose_) std::fprintf(stderr, "%6ld ms: early, %zu ops\n", static_cast<long>(std::chrono::duration_cast<milliseconds>(Clock::now() - born_).count()), dl->ops.size());
        waited_ = Clock::now();
        // At most a sixth of the time goes into this.
        early_gap_ = std::clamp(std::chrono::duration_cast<milliseconds>((waited_ - now) * 5), milliseconds(700), milliseconds(6000));
        come_back();
        tell();
    }

    // Any thread: a plain link is opened without asking the page's scripts, which could take seconds over it.
    void leave_for(const std::string &url) {
        if (!(set_.local && host_of(url) == "127.0.0.1") && elsewhere(url)) {
            wire_.event("{\"t\":\"elsewhere\",\"url\":" + json_text(url) + "}");
            return;
        }
        wire_.event("{\"t\":\"opening\",\"url\":" + json_text(url) + "}");
        {
            std::lock_guard<std::mutex> lock(click_mutex_);
            if ((leaving_ || fetching_) && going_ == url) return;  // pressed again: it is on its way
            next_ = going_ = url;
            leaving_ = true;
        }
        browser_->leave([this] {
            std::string to;
            {
                std::lock_guard<std::mutex> lock(click_mutex_);
                to.swap(next_);
            }
            if (!to.empty()) browser_->go_to(to);  // (else a later one took this one's place)
        });
    }

    // Scrolls to the element a #fragment names.
    void section(const std::string &url) {
        const size_t hash = url.find('#');
        if (hash == std::string::npos || hash + 1 == url.size()) return;
        browser_->evaluate("(function(n){try{n=decodeURIComponent(n)}catch(e){}var e=document.getElementById(n)||document.getElementsByName(n)[0];if(e)e.scrollIntoView()})(" + json_text(url.substr(hash + 1)) + ")");
        hurry_ = true;
    }

    // What the page's scripts have put near the top of its tree since (cookie notices, mostly) is hidden too, by the
    // rules for its classes and ids. A few looks, not a watch: laying out is dear enough on the TV.
    void hide_later() {
        static constexpr int kLooks[] = {700, 1500, 3000, 5000, 8000, 12000, 20000};
        const auto due = [this] { return looked_ < std::size(kLooks) && Clock::now() - came_ >= milliseconds(kLooks[looked_]); };
        if (!blocking_ || !blocker_.loaded() || leaving_ || fetching_ || fresh_ || !due()) return;
        while (due()) ++looked_;
        const std::string words = browser_->evaluate(
            "(function(){var q=document.body?[[document.body,0]]:[],s=new Set();for(var i=0;i<q.length&&i<1500;i++){var e=q[i][0],d=q[i][1],c=e.getAttribute('class');"
            "if(e.id)s.add(String(e.id));if(c)c.split(/\\s+/).forEach(function(w){s.add(w)});if(d<6)for(var k=e.firstElementChild;k;k=k.nextElementSibling)q.push([k,d+1])}"
            "return Array.from(s).join(' ')})()");
        if (words.rfind("Error:", 0) == 0) return;
        std::istringstream lines(blocker_.hiding_more(hides_for_, words));
        std::string css;
        for (std::string line; std::getline(lines, line);)
            if (("\n" + hides_).find("\n" + line + "\n") == std::string::npos && hidden_later_.insert(line).second) css += line + "\n";
        if (verbose_) std::fprintf(stderr, "later: %zu bytes of words, %zu of rules\n", words.size(), css.size());
        if (!css.empty()) browser_->evaluate("(function(t){var s=document.createElement('style');s.textContent=t;(document.head||document.documentElement).appendChild(s)})(" + json_text(css) + ")");
    }

    // Back on a page: to where it was scrolled, once it is long enough again.
    void come_back() {
        const float to = back_to_;
        if (to <= 0) return;
        if (Clock::now() > back_until_) {
            back_to_ = 0;
            return;
        }
        if (page_->display_list()->height >= to + static_cast<float>(css_h_)) {
            page_->scroll_to(page_->scroll_x(), to);
            back_to_ = 0;
        }
    }

    // Any thread: where the page is scrolled and whether a drop-down is open, when that changed.
    void tell() {
        std::lock_guard<std::mutex> lock(told_mutex_);
        const float z = zoom_, sx = page_->scroll_x(), sy = page_->scroll_y();
        std::ostringstream o;
        o << "{\"t\":\"view\",\"x\":" << std::lround(sx * z) << ",\"y\":" << std::lround(sy * z) << ",\"list\":" << (page_->list_open() ? "true" : "false");
        o << "}";
        std::string s = o.str();
        if (s == told_) return;
        told_ = s;
        wire_.event(s);
    }

    void post(std::function<void()> fn) {
        browser_->post([this, fn = std::move(fn)] {
            fn();
            hurry_ = true;
        });
    }

    // post(), before what else waits.
    void first(std::function<void()> fn) {
        browser_->post_first([this, fn = std::move(fn)] {
            fn();
            hurry_ = true;
        });
    }

    // --- the command thread ---------------------------------------------------------------------------------

    void commands() {
        std::string line;
        while (std::getline(std::cin, line)) command(line);
        _exit(0);  // the app has gone, or is done with this page
    }

    void command(const std::string &line) {
        std::istringstream in(line);
        std::string what;
        in >> what;
        const auto rest = [&] {
            const size_t at = line.find(' ');
            return at == std::string::npos ? std::string() : line.substr(at + 1);
        };
        lwv::render::Page *page = page_.get();
        const auto vh = static_cast<float>(css_h_);
        if (what != "pause" && what != "resume" && what != "hover") back_to_ = 0;
        if (what == "open") {
            post([this, url = rest()] { browser_->open(url); });
        } else if (what == "go") {
            post([this, url = rest()] { browser_->go_to(url); });
        } else if (what == "reload") {
            post([this] { browser_->reload(); });
        } else if (what == "back") {
            if (fetching_) browser_->cancel_load();
            // Before what else waits, but not before the page that is being opened.
            const auto go = [this, page] {
                hurry_ = true;
                if (page->list_open()) return page->list_close();
                returning_ = true;
                if (!browser_->back()) {
                    returning_ = false;
                    wire_.event("{\"t\":\"nowhere\"}");
                } else {
                    wire_.event("{\"t\":\"went\"}");
                }
            };
            leaving_ ? browser_->post(go) : browser_->post_first(go);
        } else if (what == "move") {
            int dx = 0, dy = 0;
            in >> dx >> dy;
            if (page->list_open()) {
                if (dy != 0) post([page, dy] { page->list_move(dy); });
            } else {
                // The arrow keys scroll; links are for the pointer.
                const float x = page->scroll_x(), y = page->scroll_y(), by = static_cast<float>(dy) * vh * 0.22f;
                page->scroll_by(static_cast<float>(dx) * vh * 0.22f, by);
                // Nothing more that way: the app has its menu there.
                if (dx != 0 && page->scroll_x() == x) wire_.event("{\"t\":\"edge\",\"dx\":" + std::to_string(dx) + "}");
                // The page itself does not scroll (any more): what does in the middle of the screen, as with the wheel.
                if (dy != 0 && page->scroll_y() == y && page->wheel_is_ours()) post([this, page, by] { page->wheel(static_cast<float>(css_w_) / 2, static_cast<float>(css_h_) / 2, 0, by); });
            }
        } else if (what == "page") {
            int d = 0;
            in >> d;
            if (page->list_open()) post([page, d] { page->list_move(d * 8); });
            else page->scroll_by(0, static_cast<float>(d) * vh * 0.86f);
        } else if (what == "activate") {  // the marked row of an open drop-down
            first([page] {
                if (page->list_open()) page->list_choose();
            });
        } else if (what == "click" || what == "hover") {
            float x = 0, y = 0;
            in >> x >> y;
            x /= zoom_, y /= zoom_;
            if (what == "click") {
                {
                    std::lock_guard<std::mutex> lock(click_mutex_);
                    click_ = {x, y};
                }
                first([this, page, x, y] {
                    {
                        std::lock_guard<std::mutex> lock(click_mutex_);
                        if (!click_) return;  // early() had it
                        click_.reset();
                    }
                    if (const std::string to = page->link_at(x, y); !to.empty()) return leave_for(to);
                    page->pointer_move(x, y);
                    page->pointer_down(x, y);
                    page->pointer_up(x, y);
                    typed();
                    wire_.event("{\"t\":\"pressed\"}");
                });
            } else if (!hovering_.exchange(true)) {
                browser_->post([this, page, x, y] {
                    hovering_ = false;
                    page->pointer_move(x, y);
                });
            }
        } else if (what == "wheel") {
            float x = 0, y = 0, by = 0;
            in >> x >> y >> by;
            x /= zoom_, y /= zoom_, by /= zoom_;
            if (page->list_open()) post([page, by] { page->list_move(by > 0 ? 1 : -1); });
            else if (page->wheel_is_ours()) post([page, x, y, by] { page->wheel(x, y, 0, by); });
            else page->scroll_by(0, by);
        } else if (what == "zoom") {  // the page's width in CSS pixels
            int w = 0;
            in >> w;
            if (w < 320 || w > 3840) return;
            post([this, page, w] {
                const float part = page->scroll_y() / std::max(1.0f, page->display_list()->height);
                set_.css_width = w;
                sizes();
                page->set_viewport(css_w_, css_h_);
                page->update();
                page->scroll_to(0, part * page->display_list()->height);
                repaint_ = true;
            });
        } else if (what == "scripts" || what == "images" || what == "ads") {
            int on = 1;
            in >> on;
            post([this, what, on] {
                if (what == "scripts") browser_->set_scripts(on != 0);
                else if (what == "images") images_ = on != 0, browser_->set_load_images(on != 0);
                else blocking_ = on == 0;
                returning_ = true;  // to where it is scrolled now
                browser_->reload();
            });
        } else if (what == "pause" || what == "resume") {
            std::lock_guard<std::mutex> lock(pause_mutex_);
            paused_ = what == "pause";
            pause_cv_.notify_all();
            return;
        }
        tell();
    }

    // Typing is not offered: the app says so.
    void typed() {
        if (page_->focused_is_text()) wire_.event("{\"t\":\"typing\"}");
    }

    Setup set_;
    Wire wire_;
    Text text_;
    Pictures pictures_;
    Painter painter_;
    std::unique_ptr<lwv::Browser> browser_;
    std::unique_ptr<lwv::render::Page> page_;
    std::atomic<float> zoom_{2};
    std::atomic<int> css_w_{960}, css_h_{540};
    std::atomic<bool> hurry_{false}, repaint_{false}, hovering_{false}, returning_{false}, paused_{false}, fetching_{false}, images_{true};
    std::mutex pause_mutex_;
    std::condition_variable pause_cv_;
    std::mutex told_mutex_;

    std::string told_;
    // Engine thread: where each page was left.
    std::string at_, title_;
    Blocker blocker_;
    bool blocking_ = true;
    std::string hides_, hides_for_;  // the document's style sheet of hidden ads
    std::set<std::string> hidden_later_;  // the rules added to it by hide_later()
    size_t looked_ = 0;
    Clock::time_point came_{};
    bool failed_ = false, fresh_ = false, find_section_ = false, verbose_ = false;
    Clock::time_point waited_{};       // when early() last looked
    milliseconds early_gap_{700};
    std::atomic<bool> leaving_{false};  // a link was opened; until its loading starts
    std::mutex click_mutex_;
    std::optional<std::pair<float, float>> click_;
    std::string next_, going_;  // the link being opened, until it is started and after
    const Clock::time_point born_ = Clock::now();
    std::map<std::string, float> left_;
    std::atomic<float> back_to_{0};
    Clock::time_point back_until_{};
};

}  // namespace

int main(int argc, char **argv) {
    // Nothing else may write to the app's pipe.
    const int out = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
    dup2(STDERR_FILENO, STDOUT_FILENO);
    signal(SIGPIPE, SIG_IGN);
    prctl(PR_SET_PDEATHSIG, SIGKILL);
    setpriority(PRIO_PROCESS, 0, 5);  // the app draws first
    if (const int fd = ::open("/proc/self/oom_score_adj", O_WRONLY | O_CLOEXEC); fd >= 0) {  // and lives longest
        if (::write(fd, "900", 3) < 0) {}
        close(fd);
    }
#ifdef __GLIBC__
    mallopt(M_MMAP_THRESHOLD, 1 << 20);  // pictures give their memory back when they go
    mallopt(M_ARENA_MAX, 2);
#endif
    for (const char *v : {"http_proxy", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"}) unsetenv(v);  // addresses are checked here

    Setup s;
    for (int i = 1; i < argc; ++i) {
        const std::string a = argv[i];
        const auto value = [&] { return i + 1 < argc ? std::string(argv[++i]) : std::string(); };
        if (a == "--fonts") s.fonts = value();
        else if (a == "--app-fonts") s.app_fonts = value();
        else if (a == "--cache") s.cache = value();
        else if (a == "--size") std::sscanf(value().c_str(), "%dx%d", &s.width, &s.height);
        else if (a == "--css-width") s.css_width = std::clamp(std::atoi(value().c_str()), 320, 3840);
        else if (a == "--no-images") s.images = false;
        else if (a == "--no-scripts") s.scripts = false;
        else if (a == "--ads") s.ads = true;
        else if (a == "--allow-local") s.local = true;  // tests: fixtures on this machine. The app never gives it.
        else {
            std::fprintf(stderr, "usage: lwv-page --fonts DIR [--app-fonts DIR] [--cache DIR] [--size WxH] [--css-width N] [--no-images] [--no-scripts] [--ads]\n");
            return 2;
        }
    }
    if (s.width < 320 || s.height < 240) return 2;
    return Helper(std::move(s), out).run();
}
