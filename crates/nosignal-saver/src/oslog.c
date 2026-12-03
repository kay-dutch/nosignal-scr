/* Mirror a log line to the unified log, readable with
 *   log show --predicate 'subsystem == "com.kay-dutch.nosignal"'
 * os_log is a C macro, so Rust calls it through this function.  The text is
 * marked public so it is not redacted to <private>. */
#include <os/log.h>

static os_log_t nosignal_log;

void nosignal_os_log(const char *message) {
    if (nosignal_log == NULL) {
        nosignal_log = os_log_create("com.kay-dutch.nosignal", "saver");
    }
    os_log_with_type(nosignal_log, OS_LOG_TYPE_DEFAULT, "%{public}s", message);
}
