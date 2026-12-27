// Host test of plc_number.c, from this folder:
//   cc -Wall -Werror -fsanitize=address,undefined -Istub -I../include \
//      plc_number_test.c ../plc_number.c -lm -o /tmp/plc_number_test && /tmp/plc_number_test
#undef NDEBUG
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <string.h>
#include "plc_number.h"

static bool json(const char *text, double expect) {
    double got = -99;
    return plc_number_from_json(text, &got) && got == expect;
}

int main(void) {
    plc_value_t v;
    double d;

    assert(!plc_number_to_value(PLC_TYPE_REAL, 10.7, &v));
    assert(v.type == PLC_TYPE_REAL && v.real_val == 10.7f);
    assert(!plc_number_to_value(PLC_TYPE_INT, -32768, &v) && v.int_val == -32768);
    assert(!plc_number_to_value(PLC_TYPE_DWORD, 4294967295.0, &v) && v.dword_val == 4294967295u);
    assert(!plc_number_to_value(PLC_TYPE_BOOL, 1, &v) && v.bool_val);
    assert(!plc_number_to_value(PLC_TYPE_TIME, 1500, &v) && v.time_val == 1500);
    assert(plc_number_to_value(PLC_TYPE_INT, 10.7, &v));
    assert(plc_number_to_value(PLC_TYPE_INT, 32768, &v));
    assert(plc_number_to_value(PLC_TYPE_BYTE, -1, &v));
    assert(plc_number_to_value(PLC_TYPE_WORD, 65536, &v));
    assert(plc_number_to_value(PLC_TYPE_BOOL, 2, &v));
    assert(plc_number_to_value(PLC_TYPE_REAL, 1e39, &v));
    assert(plc_number_to_value(PLC_TYPE_REAL, NAN, &v));
    assert(plc_number_to_value(PLC_TYPE_STRING, 1, &v));

    assert(json("{\"value\":10.7}", 10.7));
    assert(json("{ \"value\" : -1.5e2 , \"x\": 1}", -150));
    assert(json("{\"value\":true}", 1));
    assert(json("{\"value\": false }", 0));
    const char *bad[] = {"", "{}", "{\"value\"}", "{\"value\":}", "{\"value\":\"5\"}",
                         "{\"value\":null}", "{\"value\":nan}", "{\"value\":0x10}",
                         "{\"value\":1.2.3}", "{\"value\":5", "{\"value\":truex}"};
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        assert(!plc_number_from_json(bad[i], &d));
    }

    char buf[32];
    v = (plc_value_t){.type = PLC_TYPE_REAL, .real_val = 12.5f};
    assert(plc_number_print_json(buf, sizeof(buf), "speed", &v) == 12);
    assert(strcmp(buf, "\"speed\":12.5") == 0);
    assert(plc_number_print_json(buf, 12, "speed", &v) == 0);
    v.real_val = NAN;
    assert(plc_number_print_json(buf, sizeof(buf), "speed", &v) == 0);
    v = (plc_value_t){.type = PLC_TYPE_DWORD, .dword_val = 4294967295u};
    assert(plc_number_print_json(buf, sizeof(buf), "d", &v) == 14);

    puts("plc_number: ok");
    return 0;
}
