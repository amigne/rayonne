-- How each user reads each book. No row means the defaults for its format.
CREATE TABLE reader_settings (
    user_id     uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id     uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    double_page boolean NOT NULL,
    rtl         boolean NOT NULL,
    PRIMARY KEY (user_id, book_id)
);
