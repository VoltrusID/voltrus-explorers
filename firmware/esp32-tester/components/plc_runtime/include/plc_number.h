#pragma once

#include <stdbool.h>
#include "plc_bytecode.h"

/**
 * Convert a number to a value of type `type`, without rounding or clamping.
 * BOOL takes 0 or 1; strings take no number.
 * @return NULL on success, else why the type cannot hold the number
 */
const char *plc_number_to_value(plc_value_type_t type, double number, plc_value_t *out);

/**
 * Read the "value" of a JSON object such as {"value": 10.7}. Takes a number,
 * true (1) or false (0).
 * @return false when there is none
 */
bool plc_number_from_json(const char *json, double *out);

/**
 * Write `"name":number` for one variable, without a separator.
 * @return its length; 0 when the variable has no number JSON can hold (NaN,
 *         infinity) or when it does not fit in `buf`
 */
int plc_number_print_json(char *buf, int buf_len, const char *name, const plc_value_t *val);
