#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef void (*roomserver_log_fn)(const char *line, void *context);

typedef void (*roomserver_record_fn)(uint64_t account, const char *key, const uint8_t *value, size_t length, bool removed, void *context);

uint16_t roomserver_start(uint64_t title_id, roomserver_log_fn log, roomserver_record_fn record, void *context);
void roomserver_stop(void);
bool roomserver_keep(uint64_t account, const char *key, const uint8_t *value, size_t length);
bool roomserver_own_scores_only(uint64_t account, bool own_only);
bool roomserver_friends(uint64_t account, const uint64_t *friends, size_t count);

typedef struct {
    int64_t value;
    uint64_t time;
    size_t board_length;
    int8_t lower_is_better;
    char name[128];
} roomserver_score;

bool roomserver_read_score(const char *key, const uint8_t *value, size_t length, roomserver_score *score);
size_t roomserver_matched(uint64_t *accounts, size_t capacity);
size_t roomserver_nat_check(const uint8_t *request, size_t length, uint32_t from_address, uint16_t from_port,
                            uint32_t to_address, uint16_t to_port, const uint32_t *servers,
                            uint8_t *reply, size_t capacity, uint32_t *source_address, uint16_t *source_port);

typedef struct roomserver_relay roomserver_relay;
typedef struct {
    uint8_t to_room;
    uint32_t address;
    uint16_t port;
    uint16_t local_port;
} roomserver_relay_output;

roomserver_relay *roomserver_relay_new(uint32_t server_address, uint16_t server_port, uint32_t own_address);
void roomserver_relay_free(roomserver_relay *relay);
bool roomserver_relay_relays(const roomserver_relay *relay, uint16_t port);
size_t roomserver_relay_from_engine(const roomserver_relay *relay, uint16_t client_port, const uint8_t *data, size_t length,
                                    uint8_t *out, size_t capacity, roomserver_relay_output *meta);
size_t roomserver_relay_from_room(const roomserver_relay *relay, uint32_t from_address, uint16_t from_port, uint16_t to_port,
                                  const uint8_t *data, size_t length, uint8_t *out, size_t capacity, roomserver_relay_output *meta);
