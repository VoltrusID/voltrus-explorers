#include "plc_number.h"
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// No ESP-IDF calls in this file: test/plc_number_test.c runs it on the host.

static const char *const NOT_WHOLE = "The variable takes whole numbers only";
static const char *const OUT_OF_RANGE = "The value is outside the variable's range";

static const char *check_integer(double number, double min, double max) {
    if (number != floor(number)) return NOT_WHOLE;
    if (number < min || number > max) return OUT_OF_RANGE;
    return NULL;
}

const char *plc_number_to_value(plc_value_type_t type, double number, plc_value_t *out) {
    if (!isfinite(number)) return "The value is not a number";
    memset(out, 0, sizeof(*out));
    out->type = type;
    const char *err = NULL;
    switch (type) {
        case PLC_TYPE_BOOL:
            if (number != 0 && number != 1) return "The variable takes 0 or 1";
            out->bool_val = number == 1;
            break;
        case PLC_TYPE_BYTE:
            if (!(err = check_integer(number, 0, UINT8_MAX))) out->byte_val = (uint8_t)number;
            break;
        case PLC_TYPE_WORD:
            if (!(err = check_integer(number, 0, UINT16_MAX))) out->word_val = (uint16_t)number;
            break;
        case PLC_TYPE_DWORD:
            if (!(err = check_integer(number, 0, UINT32_MAX))) out->dword_val = (uint32_t)number;
            break;
        case PLC_TYPE_INT:
            if (!(err = check_integer(number, INT16_MIN, INT16_MAX))) out->int_val = (int16_t)number;
            break;
        case PLC_TYPE_DINT:
            if (!(err = check_integer(number, INT32_MIN, INT32_MAX))) out->dint_val = (int32_t)number;
            break;
        case PLC_TYPE_TIME:
            if (!(err = check_integer(number, INT32_MIN, INT32_MAX))) out->time_val = (int32_t)number;
            break;
        case PLC_TYPE_REAL:
            if (fabs(number) > 3.4028234663852886e38) return OUT_OF_RANGE;
            out->real_val = (float)number;
            break;
        default:
            return "The variable is not a number";
    }
    return err;
}

bool plc_number_from_json(const char *json, double *out) {
    const char *p = strstr(json, "\"value\"");
    if (!p) return false;
    p += strlen("\"value\"");
    p += strspn(p, " \t\r\n");
    if (*p++ != ':') return false;
    p += strspn(p, " \t\r\n");

    const char *end;
    if (strncmp(p, "true", 4) == 0) {
        *out = 1;
        end = p + 4;
    } else if (strncmp(p, "false", 5) == 0) {
        *out = 0;
        end = p + 5;
    } else {
        // strtod also takes "nan", "inf" and hex, which are not JSON.
        size_t len = strspn(p, "+-0123456789.eE");
        char *stop;
        *out = strtod(p, &stop);
        if (len == 0 || stop != p + len) return false;
        end = stop;
    }
    end += strspn(end, " \t\r\n");
    return *end == ',' || *end == '}';
}

int plc_number_print_json(char *buf, int buf_len, const char *name, const plc_value_t *val) {
    double number;
    switch (val->type) {
        case PLC_TYPE_BOOL:   number = val->bool_val ? 1.0 : 0.0; break;
        case PLC_TYPE_BYTE:   number = val->byte_val; break;
        case PLC_TYPE_INT:    number = val->int_val; break;
        case PLC_TYPE_DINT:   number = val->dint_val; break;
        case PLC_TYPE_REAL:   number = val->real_val; break;
        case PLC_TYPE_TIME:   number = val->time_val; break;
        case PLC_TYPE_WORD:   number = val->word_val; break;
        case PLC_TYPE_DWORD:  number = val->dword_val; break;
        case PLC_TYPE_STRING: number = val->str_idx; break;
        default:              number = 0; break;
    }
    if (!isfinite(number)) return 0;
    const char *format = val->type == PLC_TYPE_REAL ? "\"%s\":%.6g" : "\"%s\":%.0f";
    int len = snprintf(buf, buf_len, format, name, number);
    return len > 0 && len < buf_len ? len : 0;
}
