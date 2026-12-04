export const projectQueryKeys = {
    likedLists: (viewerId) => ["projects", "liked", viewerId],
    liked: (viewerId, page) => [...projectQueryKeys.likedLists(viewerId), page],
    browse: (params) => ["projects", "browse", params],
};