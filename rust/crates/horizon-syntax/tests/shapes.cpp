// A bit of everything that C++ code is made of, for `no_line_of_it_is_given_up` in `cpp_highlight.rs`.
#include <algorithm>
#include <cstdint>
#include <functional>
#include <map>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#define SHAPES_VERSION 3
#define AREA(w, h) ((w) * (h))

#if defined(_WIN32) && !defined(SHAPES_STATIC)
#  define SHAPES_API __declspec(dllexport)
#else
#  define SHAPES_API __attribute__((visibility("default")))
#endif

namespace shapes::geometry {

template <typename T, std::size_t N = 3>
struct Vector {
    T values[N]{};

    constexpr T& operator[](std::size_t index) noexcept { return values[index]; }
    constexpr const T& operator[](std::size_t index) const noexcept { return values[index]; }

    friend bool operator==(const Vector& left, const Vector& right) = default;
};

enum class Kind : std::uint8_t { Roof, Wall, Window = 7 };

struct Shape {
    std::string name;
    int sides;
    double width, height;
    Kind kind = Kind::Wall;
    std::optional<Vector<float, 2>> place;
};

class SHAPES_API House final : public std::enable_shared_from_this<House> {
public:
    using Listener = std::function<void(const Shape&, double)>;

    explicit House(std::vector<Shape> shapes) : shapes_(std::move(shapes)), total_{0.0} {}
    House(const House&) = delete;
    House& operator=(const House&) = delete;
    virtual ~House() = default;

    [[nodiscard]] double total() const { return total_; }
    void listen(Listener listener) { listeners_.push_back(std::move(listener)); }
    double measure(bool again = false);

private:
    std::vector<Shape> shapes_;
    std::vector<Listener> listeners_;
    mutable double total_;
    static inline int built = 0;
};

static double area(const Shape& shape) {
    double full = shape.width * shape.height;
    return shape.sides == 3 ? full / 2.0 : full;
}

double House::measure(bool again) {
    if (!again && total_ > 0.0) {
        return total_;
    }
    std::map<std::string, double> areas;
    for (const Shape& shape : shapes_) {
        const double one = area(shape);
        areas[shape.name] += one;
        for (auto& listener : listeners_) listener(shape, one);
    }
    total_ = 0.0;
    for (const auto& [name, one] : areas) {
        total_ += one;
    }
    switch (static_cast<int>(areas.size())) {
        case 0:
            throw std::runtime_error("no shapes at all\n");
        case 1:
            [[fallthrough]];
        default:
            break;
    }
    return total_;
}

template <typename Range, typename Less = std::less<>>
auto largest(Range&& range, Less less = {}) -> decltype(std::begin(range)) {
    return std::max_element(std::begin(range), std::end(range), [&less](const auto& a, const auto& b) mutable {
        return less(area(a), area(b));
    });
}

}  // namespace shapes::geometry

int main(int argc, char** argv) {
    using namespace shapes::geometry;
    std::vector<Shape> shapes = {{"roof", 3, 4.0, 1.5}, {"wall", 4, 4.0, 2.5}};
    std::vector<std::vector<std::unique_ptr<int>>> nested;
    const char* text = R"(raw "text" in here)";
    unsigned long long count = 0xFFULL + 1'000'000 + 0b1010;
    auto house = std::make_shared<House>(shapes);
    house->listen([&](const Shape& shape, double one) { std::printf("%s %.2f\n", shape.name.c_str(), one); });
    int* pointer = argc > 1 ? new int[4]{1, 2, 3, 4} : nullptr;
    delete[] pointer;
    goto end;
end:
    std::printf("%zu shapes, %f, %s %llu %s\n", shapes.size(), house->measure(true), text, count, argv[0]);
    return 0;
}
