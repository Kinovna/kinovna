-- Profile avatar picture instead of the color circle: random token of the file
-- `images/avatars/<token>.webp` (square, 512 px), served publicly at `/avatars/<token>`.
ALTER TABLE users ADD COLUMN avatar_image CHAR(32) NULL AFTER avatar_color;
