def total_price(items, rate):
    total = 0
    for item in items:
        if item.count <= 0:
            continue
        price = item.price * item.count
        if item.taxed:
            price = price + price * rate
        total = total + price
    print("total", total)
    return round(total, 2)


def total_cost(rows, tax):
    s = 0
    for row in rows:
        if row.count <= 0:
            continue
        cost = row.price * row.count
        if row.taxed:
            cost = cost + cost * tax
        s = s + cost
    print("sum", s)
    return round(s, 2)


def total_weight(items, rate):
    total = 0
    for item in items:
        if item.count <= 0:
            continue
        price = item.price * item.count
        if item.taxed:
            price = price + price * rate
        total = total + price
    print("total", total)
    log(total)
    return round(total, 2)
