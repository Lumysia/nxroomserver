#include <stddef.h>
#include <stdint.h>

typedef void (*roomserver_log_fn)(const char *line, void *context);

uint16_t roomserver_start(uint64_t title_id, roomserver_log_fn log, void *context);
void roomserver_stop(void);
size_t roomserver_nat_check(const uint8_t *request, size_t length, uint32_t from_address, uint16_t from_port,
                            uint32_t to_address, uint16_t to_port, const uint32_t *servers,
                            uint8_t *reply, size_t capacity, uint32_t *source_address, uint16_t *source_port);
